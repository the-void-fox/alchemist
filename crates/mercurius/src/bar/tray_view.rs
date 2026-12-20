//! Трей на панели: ряд значков (серые, в цвете — под курсором) и меню
//! значка — карточка под ним на прозрачном слое во весь экран: щелчок мимо
//! карточки или Esc закрывает.

use std::{any::Any, time::Duration};

use accesskit::{Node, Role};
use mercurius::{
    icons::AppIcon,
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

/// Пункт меню: из dbusmenu трея или из списка устройств Bluetooth.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub separator: bool,
    /// Флажок или переключатель: включён ли.
    pub toggle: Option<bool>,
    pub children: Vec<Entry>,
}

/// Значок, готовый к показу.
#[derive(Clone)]
pub struct Icon {
    pub key: String,
    pub title: String,
    pub icon: Option<AppIcon>,
    /// Программа просит внимания: метка цвета сигнала.
    pub attention: bool,
}

const GAP: f64 = 4.0;
const PAD: f64 = 6.0;

pub struct TrayIcons {
    id: String,
    icons: Vec<Icon>,
    letters: Vec<Option<Layout<Rgba>>>,
    size: f64,
    gray: bool,
    hover: Option<usize>,
    pressed: Option<usize>,
    fade: Tween,
    rects: Vec<Rect>,
}

impl TrayIcons {
    pub fn new(id: &str, size: f64, gray: bool) -> Self {
        Self {
            id: id.into(),
            icons: Vec::new(),
            letters: Vec::new(),
            size,
            gray,
            hover: None,
            pressed: None,
            fade: Tween::new(0.0),
            rects: Vec::new(),
        }
    }

    pub fn set_icons(&mut self, icons: Vec<Icon>) {
        self.letters = icons.iter().map(|_| None).collect();
        self.icons = icons;
        self.hover = None;
        self.pressed = None;
    }

    /// Какой значок в точке (координаты поверхности).
    pub fn at(&self, p: Point) -> Option<usize> {
        self.rects.iter().position(|r| r.contains(p))
    }

    pub fn key(&self, i: usize) -> Option<&str> {
        self.icons.get(i).map(|i| i.key.as_str())
    }

    pub fn rect(&self, i: usize) -> Option<Rect> {
        self.rects.get(i).copied()
    }

    pub fn hovered(&self) -> Option<usize> {
        self.hover
    }

    fn layout_rects(&mut self, rect: Rect) {
        let cell = self.size + PAD;
        let y = rect.center().y - cell / 2.0;
        self.rects = (0..self.icons.len())
            .map(|i| {
                let x = rect.x0 + i as f64 * (cell + GAP);
                Rect::new(x, y, x + cell, y + cell)
            })
            .collect();
    }
}

impl Widget for TrayIcons {
    fn kind(&self) -> &'static str {
        "tray"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.letters = self.icons.iter().map(|_| None).collect();
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        let n = self.icons.len() as f64;
        if n == 0.0 {
            return (0.0, 0.0);
        }
        let cell = self.size + PAD;
        (n * cell + (n - 1.0) * GAP, cell)
    }
    fn grow(&self) -> Grow {
        Grow::NONE
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        self.layout_rects(rect);
        let c = cx.theme.colors.clone();
        let hover = self.fade.value(cx.now);
        for (i, r) in self.rects.clone().into_iter().enumerate() {
            let on = self.hover == Some(i);
            if on && hover > 0.0 {
                painter.fill(r, cx.theme.shape.radius, c.surface_hover.fade(hover));
            }
            let inner = Rect::from_center_size(r.center(), (self.size, self.size));
            let item = &self.icons[i];
            match &item.icon {
                Some(icon) => icon.paint(
                    painter,
                    inner,
                    on || !self.gray,
                    if on { 1.0 } else { 0.85 },
                ),
                None => {
                    // Значка нет — первая буква названия.
                    if self.letters[i].is_none() {
                        let letter: String = item
                            .title
                            .chars()
                            .next()
                            .map(|c| c.to_uppercase().collect())
                            .unwrap_or_else(|| "·".into());
                        self.letters[i] =
                            Some(cx.styled(&letter, TextStyle::MONO.scale(0.85), c.text_muted));
                    }
                    painter.stroke(inner, cx.theme.shape.radius, 1.0, c.line_strong);
                    if let Some(l) = &self.letters[i] {
                        let (w, h) = (f64::from(l.width()), f64::from(l.height()));
                        painter.text(l, inner.center().x - w / 2.0, inner.center().y - h / 2.0);
                    }
                }
            }
            if item.attention {
                let dot = Rect::from_center_size(Point::new(r.x1 - 3.0, r.y1 - 3.0), (4.0, 4.0));
                painter.fill(dot, 2.0, c.signal);
            }
        }
    }
    fn input(&mut self, cx: &mut Cx, _: Rect, input: Input) -> Option<Response> {
        let motion = cx.motion("cell", "hover", &self.id);
        match input {
            Input::Enter(p) | Input::Move(p) => {
                let at = self.at(p);
                if at != self.hover {
                    self.hover = at;
                    self.fade = Tween::new(0.0);
                    self.fade.go(1.0, &motion, cx.now);
                }
            }
            Input::Leave => {
                self.hover = None;
                self.pressed = None;
            }
            Input::Press(p) => self.pressed = self.at(p),
            Input::Release(p) => {
                let i = self.pressed.take()?;
                return (self.at(p) == Some(i)).then_some(Response::Selected(i));
            }
            Input::Scroll(steps) => return self.hover.map(|_| Response::Changed(steps)),
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.fade.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Toolbar);
        let names: Vec<&str> = self.icons.iter().map(|i| i.title.as_str()).collect();
        node.set_label(format!("Трей: {}", names.join(", ")));
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Строка меню.
struct Row {
    /// id пункта dbusmenu; у заголовка подменю и черты — нет.
    id: Option<i32>,
    label: String,
    enabled: bool,
    separator: bool,
    toggle: Option<bool>,
    depth: usize,
    layout: Option<Layout<Rgba>>,
}

const ROW: f64 = 30.0;
const SEP: f64 = 9.0;

/// Меню значка: карточка под точкой `anchor` (середина по x, верх по y)
/// или, у панели снизу (`above`), над ней.
pub struct Menu {
    id: String,
    rows: Vec<Row>,
    anchor: Point,
    above: bool,
    hover: Option<usize>,
    pressed: bool,
    card: Rect,
    row_rects: Vec<Rect>,
}

fn flatten(entries: &[Entry], depth: usize, out: &mut Vec<Row>) {
    for e in entries {
        if e.separator {
            out.push(Row {
                id: None,
                label: String::new(),
                enabled: false,
                separator: true,
                toggle: None,
                depth,
                layout: None,
            });
        } else if !e.children.is_empty() {
            // Подменю — заголовком, а его пункты — ниже, с отступом.
            out.push(Row {
                id: None,
                label: e.label.clone(),
                enabled: false,
                separator: false,
                toggle: None,
                depth,
                layout: None,
            });
            flatten(&e.children, depth + 1, out);
        } else {
            out.push(Row {
                id: Some(e.id),
                label: e.label.clone(),
                enabled: e.enabled,
                separator: false,
                toggle: e.toggle,
                depth,
                layout: None,
            });
        }
    }
}

impl Menu {
    pub fn new(id: &str, entries: &[Entry], anchor: Point, above: bool) -> Self {
        let mut rows = Vec::new();
        flatten(entries, 0, &mut rows);
        // Черты по краям и подряд — лишние.
        rows.dedup_by(|a, b| a.separator && b.separator);
        while rows.first().is_some_and(|r| r.separator) {
            rows.remove(0);
        }
        while rows.last().is_some_and(|r| r.separator) {
            rows.pop();
        }
        Self {
            id: id.into(),
            rows,
            anchor,
            above,
            hover: None,
            pressed: false,
            card: Rect::ZERO,
            row_rects: Vec::new(),
        }
    }

    fn clickable(&self, i: usize) -> bool {
        self.rows
            .get(i)
            .is_some_and(|r| r.id.is_some() && r.enabled && !r.separator)
    }

    /// id пункта в строке `i`.
    pub fn entry(&self, i: usize) -> Option<i32> {
        self.clickable(i).then(|| self.rows[i].id).flatten()
    }

    fn row_at(&self, p: Point) -> Option<usize> {
        self.row_rects
            .iter()
            .position(|r| r.contains(p))
            .filter(|&i| self.clickable(i))
    }

    /// Стрелками: следующий пункт, который можно выбрать.
    pub fn step(&mut self, down: bool) {
        let n = self.rows.len();
        if n == 0 {
            return;
        }
        let mut i = self.hover.unwrap_or(if down { n - 1 } else { 0 });
        for _ in 0..n {
            i = if down { (i + 1) % n } else { (i + n - 1) % n };
            if self.clickable(i) {
                self.hover = Some(i);
                return;
            }
        }
    }

    pub fn hovered(&self) -> Option<usize> {
        self.hover
    }
}

impl Widget for Menu {
    fn kind(&self) -> &'static str {
        "menu"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        for r in &mut self.rows {
            r.layout = None;
        }
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (0.0, 0.0)
    }
    fn grow(&self) -> Grow {
        Grow::BOTH
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = cx.theme.colors.clone();
        for r in &mut self.rows {
            if r.layout.is_none() && !r.separator {
                let (style, color) = if r.id.is_none() {
                    (TextStyle::LABEL, c.text_faint)
                } else if r.enabled {
                    (TextStyle::BODY.scale(0.95), c.text)
                } else {
                    (TextStyle::BODY.scale(0.95), c.text_faint)
                };
                r.layout = Some(cx.styled(&r.label, style, color));
            }
        }
        let indent = 14.0;
        let check = 20.0;
        let pad = 10.0;
        let widest = self
            .rows
            .iter()
            .map(|r| {
                r.layout.as_ref().map_or(0.0, |l| f64::from(l.width())) + r.depth as f64 * indent
            })
            .fold(0.0, f64::max);
        let w = (widest + check + pad * 2.0 + 12.0).clamp(200.0, 440.0);
        let h: f64 = self
            .rows
            .iter()
            .map(|r| if r.separator { SEP } else { ROW })
            .sum::<f64>()
            + pad;
        let x = (self.anchor.x - w / 2.0).clamp(rect.x0 + 8.0, (rect.x1 - 8.0 - w).max(rect.x0));
        let y = if self.above {
            self.anchor.y - h
        } else {
            self.anchor.y
        }
        .min(rect.y1 - h - 8.0)
        .max(rect.y0 + 8.0);
        self.card = Rect::new(x, y, x + w, y + h);
        let radius = cx.theme.shape.radius;
        painter.shadow(self.card, radius, 18.0, Rgba([0, 0, 0, 120]));
        painter.fill(self.card, radius, c.background);
        painter.stroke(self.card, radius, 1.0, c.line_strong);
        self.row_rects.clear();
        let mut top = y + pad / 2.0;
        for (i, r) in self.rows.iter().enumerate() {
            let rh = if r.separator { SEP } else { ROW };
            let row = Rect::new(x + 4.0, top, x + w - 4.0, top + rh);
            self.row_rects.push(row);
            if r.separator {
                painter.fill(
                    Rect::new(
                        row.x0 + 6.0,
                        row.center().y,
                        row.x1 - 6.0,
                        row.center().y + 1.0,
                    ),
                    0.0,
                    c.separator,
                );
            } else {
                if self.hover == Some(i) {
                    painter.fill(row, radius, c.surface_hover);
                    painter.fill(
                        Rect::new(row.x0, row.y0 + 6.0, row.x0 + 2.0, row.y1 - 6.0),
                        0.0,
                        c.text,
                    );
                }
                let lx = row.x0 + pad + check + r.depth as f64 * indent;
                if let Some(on) = r.toggle {
                    let mark = Rect::from_center_size(
                        Point::new(row.x0 + pad + check / 2.0 - 2.0, row.center().y),
                        (8.0, 8.0),
                    );
                    if on {
                        painter.fill(mark, 1.0, c.text);
                    } else {
                        painter.stroke(mark, 1.0, 1.0, c.line_strong);
                    }
                }
                if let Some(l) = &r.layout {
                    painter.text(l, lx, row.center().y - f64::from(l.height()) / 2.0);
                }
            }
            top += rh;
        }
    }
    fn input(&mut self, _: &mut Cx, _: Rect, input: Input) -> Option<Response> {
        match input {
            Input::Enter(p) | Input::Move(p) => {
                self.hover = self.row_at(p);
            }
            Input::Leave => self.hover = None,
            Input::Press(_) => self.pressed = true,
            Input::Release(p) => {
                if !std::mem::take(&mut self.pressed) {
                    return None;
                }
                if !self.card.contains(p) {
                    return Some(Response::Clicked);
                }
                return self.row_at(p).map(Response::Selected);
            }
            Input::Scroll(_) => {}
        }
        None
    }
    fn animating(&mut self, _: Duration) -> bool {
        false
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Menu);
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
