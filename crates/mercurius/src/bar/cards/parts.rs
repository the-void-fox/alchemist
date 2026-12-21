//! Из чего собраны карточки: строка «метка — значение», выбор с
//! квадратиком, знак-выключатель, черта и тень под плашкой.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role, Toggled};
use mercurius::{
    layout::Group,
    paint::Painter,
    text::{TextStyle, ink_bounds},
    theme::Rgba,
    ui::{Backdrop, Ui},
    widget::{Cx, Grow, Input, Key, KeyName, Response, Widget, bounds},
};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

use super::super::cell::Ink;

/// Поле строки внутри карточки: подложка под мышью шире текста на столько.
pub const PAD: f64 = 8.0;
/// Ширина строки.
pub const WIDTH: f64 = 316.0;
/// Высота строки с выбором и знака.
const ROW: f64 = 26.0;
/// Столько занимает слева квадратик выбора, а под ним — знак.
pub const LEAD: f64 = 28.0;

/// К целой точке экрана: тонкая линия не расплывается.
pub fn crisp(painter: &Painter, v: f64) -> f64 {
    let s = painter.scale();
    (v * s).floor() / s
}

/// Текст не шире `max`, обрезанный — с «…».
pub fn fitted(cx: &mut Cx, text: &str, style: TextStyle, color: Rgba, max: f64) -> Layout<Rgba> {
    let whole = cx.styled(text, style, color);
    if f64::from(whole.width()) <= max {
        return whole;
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |cx: &mut Cx, n: usize| {
        let head: String = chars[..n].iter().collect();
        cx.styled(&format!("{}…", head.trim_end()), style, color)
    };
    let (mut fits, mut wide) = (0, chars.len());
    while wide - fits > 1 {
        let middle = (fits + wide) / 2;
        if f64::from(cut(cx, middle).width()) <= max {
            fits = middle;
        } else {
            wide = middle;
        }
    }
    cut(cx, fits)
}

/// Базовая линия первой строки, от верха вёрстки.
fn baseline(layout: &Layout<Rgba>) -> f64 {
    (layout.lines().next()).map_or(0.0, |l| f64::from(l.metrics().baseline))
}

/// Черта между частями карточки, с воздухом вокруг.
pub fn rule(ui: &mut Ui) {
    ui.group(Group::column().inset(PAD, 9.0), |ui| {
        ui.separator();
    });
}

/// Тень под плашкой карточки: поля вокруг неё — `margin`.
pub struct Shade {
    pub margin: f64,
}

impl Backdrop for Shade {
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, area: Rect) {
        let [r, g, b, _] = cx.theme.colors.background.0;
        let card = area.inset(-self.margin);
        let radius = cx.theme.shape.radius;
        painter.shadow(card, radius, self.margin / 2.5, Rgba([r, g, b, 120]));
    }
}

/// Строка: метка слева, значение справа, на одной базовой линии. Без
/// значения — заголовок части карточки.
pub struct Fact {
    id: String,
    label: String,
    /// Метка — обычным текстом (имя интерфейса), а не мелкими прописными.
    name: bool,
    value: String,
    ink: Ink,
    layouts: Option<(Layout<Rgba>, Layout<Rgba>)>,
}

impl Fact {
    pub fn new(id: &str, label: &str) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            name: false,
            value: String::new(),
            ink: Ink::Full,
            layouts: None,
        }
    }

    /// Имя слева, а метка — справа.
    pub fn named(id: &str, name: &str, kind: &str) -> Self {
        Self {
            name: true,
            value: kind.into(),
            ..Self::new(id, name)
        }
    }

    pub fn ink(mut self, ink: Ink) -> Self {
        self.ink = ink;
        self
    }

    /// `true` — на вид другое.
    pub fn set(&mut self, label: &str, value: &str) -> bool {
        if (label, value) == (self.label.as_str(), self.value.as_str()) {
            return false;
        }
        self.label = label.into();
        self.value = value.into();
        self.layouts = None;
        true
    }
}

impl Widget for Fact {
    fn kind(&self) -> &'static str {
        "fact"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.layouts = None;
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (WIDTH, if self.name { 24.0 } else { 20.0 })
    }
    fn grow(&self) -> Grow {
        Grow::X
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let (left, right) = (rect.x0 + PAD, rect.x1 - PAD);
        let (label, value) = self.layouts.get_or_insert_with(|| {
            let faint = cx.theme.colors.text_faint;
            let ink = self.ink.color(cx);
            let width = right - left;
            if self.name {
                let kind = cx.styled(&self.value, TextStyle::LABEL, faint);
                let room = width - f64::from(kind.width()) - 12.0;
                let style = TextStyle::BODY.weight(500.0);
                (fitted(cx, &self.label, style, ink, room), kind)
            } else {
                let label = cx.styled(&self.label, TextStyle::LABEL, faint);
                let room = width - f64::from(label.width()) - 12.0;
                (label, fitted(cx, &self.value, TextStyle::MONO, ink, room))
            }
        });
        // Линию задаёт крупное, стоя по центру строки.
        let main = if self.name || self.value.is_empty() {
            &*label
        } else {
            &*value
        };
        let line = rect.center().y - f64::from(main.height()) / 2.0 + baseline(main);
        painter.text(label, left, line - baseline(label));
        if !self.value.is_empty() {
            let x = right - f64::from(value.width());
            // У метки справа — разрядка и после последней буквы.
            let tail = if self.name {
                let style = TextStyle::LABEL;
                f64::from(style.spacing * style.scale * cx.theme.font.size)
            } else {
                0.0
            };
            painter.text(value, x + tail, line - baseline(value));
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
        let mut node = Node::new(Role::Label);
        node.set_value(format!("{} {}", self.label, self.value).trim().to_string());
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Щёлкают или нажимают Enter и пробел: общее у выбора и знака.
struct Press {
    hover: Tween,
    pressed: bool,
}

impl Press {
    fn new() -> Self {
        Self {
            hover: Tween::new(0.0),
            pressed: false,
        }
    }

    fn input(&mut self, cx: &Cx, kind: &str, id: &str, rect: Rect, input: Input) -> bool {
        let motion = cx.motion(kind, "hover", id);
        match input {
            Input::Enter(_) => self.hover.go(1.0, &motion, cx.now),
            Input::Leave => {
                self.pressed = false;
                self.hover.go(0.0, &motion, cx.now);
            }
            Input::Press(_) => self.pressed = true,
            Input::Release(p) => {
                return std::mem::take(&mut self.pressed) && rect.contains(p);
            }
            Input::Move(_) | Input::Scroll(_) => {}
        }
        false
    }
}

fn pressed_by(key: &Key) -> bool {
    !(key.mods.ctrl || key.mods.alt || key.mods.logo)
        && matches!(key.name, KeyName::Enter | KeyName::Space)
}

/// Один из нескольких: квадратик (полный — выбран) и имя. `Clicked`.
pub struct Pick {
    id: String,
    label: String,
    on: bool,
    /// Во всю ширину карточки, а не по тексту.
    wide: bool,
    layout: Option<Layout<Rgba>>,
    press: Press,
}

impl Pick {
    pub fn new(id: &str, label: &str) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            on: false,
            wide: false,
            layout: None,
            press: Press::new(),
        }
    }

    pub fn wide(mut self) -> Self {
        self.wide = true;
        self
    }

    pub fn set(&mut self, on: bool) -> bool {
        if on == self.on {
            return false;
        }
        self.on = on;
        self.layout = None;
        true
    }

    fn color(&self, cx: &Cx) -> Rgba {
        let c = &cx.theme.colors;
        if self.on { c.text } else { c.text_muted }
    }

    /// Квадратик и промежуток: у узкого — теснее.
    fn lead(&self) -> f64 {
        if self.wide { LEAD } else { 22.0 }
    }
}

impl Widget for Pick {
    fn kind(&self) -> &'static str {
        "pick"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.layout = None;
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        if self.wide {
            return (WIDTH, ROW);
        }
        let text = cx.styled(&self.label, TextStyle::BODY, Rgba::default());
        ((self.lead() + f64::from(text.width()) + PAD).ceil(), ROW)
    }
    fn grow(&self) -> Grow {
        if self.wide { Grow::X } else { Grow::NONE }
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = cx.theme.colors.clone();
        let hover = self.press.hover.value(cx.now);
        if hover > 0.0 {
            painter.fill(rect, cx.theme.shape.radius, c.surface_hover.fade(hover));
        }
        let x = crisp(painter, rect.x0 + PAD);
        let y = crisp(painter, rect.center().y - 4.0);
        let mark = Rect::new(x, y, x + 8.0, y + 8.0);
        if self.on {
            painter.fill(mark, 1.0, c.text);
        } else {
            painter.stroke(mark.inset(-0.5), 0.5, 1.0, c.line_strong);
        }
        let (color, lead) = (self.color(cx), self.lead());
        // Ширина узкого — по тексту, с запасом на округление раскладки.
        let room = rect.width() - lead - if self.wide { PAD } else { 0.0 };
        let layout = (self.layout)
            .get_or_insert_with(|| fitted(cx, &self.label, TextStyle::BODY, color, room));
        let top = rect.center().y - f64::from(layout.height()) / 2.0;
        painter.text(layout, rect.x0 + lead, top);
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        (self.press.input(cx, "pick", &self.id, rect, input)).then_some(Response::Clicked)
    }
    fn tracks_motion(&self) -> bool {
        false
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.press.hover.moving(now)
    }
    fn focusable(&self) -> bool {
        true
    }
    fn key(&mut self, _: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        pressed_by(key).then_some(Response::Clicked)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::RadioButton);
        node.set_label(self.label.clone());
        node.set_toggled(if self.on {
            Toggled::True
        } else {
            Toggled::False
        });
        node.add_action(Action::Click);
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &ActionRequest) -> Option<Response> {
        (request.action == Action::Click).then_some(Response::Clicked)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Знак-выключатель: алхимический символ, выключенный — бледный и
/// перечёркнут. `Clicked`.
pub struct Sign {
    id: String,
    label: String,
    glyph: String,
    off: bool,
    layout: Option<Layout<Rgba>>,
    press: Press,
}

impl Sign {
    pub fn new(id: &str, label: &str, glyph: &str) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            glyph: glyph.into(),
            off: false,
            layout: None,
            press: Press::new(),
        }
    }

    pub fn set(&mut self, off: bool) -> bool {
        if off == self.off {
            return false;
        }
        self.off = off;
        self.layout = None;
        true
    }
}

impl Widget for Sign {
    fn kind(&self) -> &'static str {
        "sign"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.layout = None;
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (24.0, 24.0)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = cx.theme.colors.clone();
        let hover = self.press.hover.value(cx.now);
        if hover > 0.0 {
            painter.fill(rect, cx.theme.shape.radius, c.surface_hover.fade(hover));
        }
        let ink = if self.off { c.text_faint } else { c.text };
        let style = TextStyle::SYMBOL.scale(1.15);
        let layout = (self.layout).get_or_insert_with(|| cx.styled(&self.glyph, style, ink));
        let drawn = ink_bounds(layout).unwrap_or_default();
        let at = rect.center() - drawn.center().to_vec2();
        painter.text(layout, at.x, at.y);
        if self.off {
            let r = 7.0;
            let line = [Point::new(-r, r), Point::new(r, -r)].map(|p| rect.center() + p.to_vec2());
            painter.polyline(&line, 1.0, c.text_muted);
        }
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        (self.press.input(cx, "sign", &self.id, rect, input)).then_some(Response::Clicked)
    }
    fn tracks_motion(&self) -> bool {
        false
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.press.hover.moving(now)
    }
    fn focusable(&self) -> bool {
        true
    }
    fn key(&mut self, _: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        pressed_by(key).then_some(Response::Clicked)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Button);
        node.set_label(self.label.clone());
        node.set_toggled(if self.off {
            Toggled::True
        } else {
            Toggled::False
        });
        node.add_action(Action::Click);
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &ActionRequest) -> Option<Response> {
        (request.action == Action::Click).then_some(Response::Clicked)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
