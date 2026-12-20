//! Трей на панели: ряд значков (серые, в цвете — под курсором). Меню значка
//! — в `menu.rs`.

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
