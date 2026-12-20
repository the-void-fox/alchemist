//! Ячейка панели: мелкая метка прописными (VOL, CPU) и значение
//! моноширинным, иногда со знаком впереди. Под мышью — лёгкая подложка;
//! щелчок — `Clicked`, колесо — `Changed(шаги)`.

use std::{any::Any, time::Duration};

use accesskit::{Action, Node, Role};
use mercurius::{
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{Point, Rect};

/// Насколько заметно значение.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ink {
    #[default]
    Full,
    Muted,
    Faint,
    /// Тревога: единственный цвет темы.
    Signal,
}

/// Свёрстанное: знак, подпись, значение и ширина, меньше которой значению
/// не бывать.
type Texts = (
    Option<Layout<Rgba>>,
    Option<Layout<Rgba>>,
    Layout<Rgba>,
    f64,
);

pub struct Cell {
    id: String,
    glyph: Option<String>,
    label: Option<String>,
    value: String,
    ink: Ink,
    /// Значение — обычным шрифтом, а не моноширинным (заголовок окна).
    plain: bool,
    /// Не короче этого (часы, проценты — соседи не скачут).
    reserve: Option<String>,
    clickable: bool,
    grow: bool,
    layouts: Option<Texts>,
    /// Где нарисована в последний раз (пустой — не видна).
    rect: Rect,
    hover: Tween,
    pressed: bool,
}

const PAD: f64 = 8.0;
const GAP: f64 = 6.0;

impl Cell {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.into(),
            glyph: None,
            label: None,
            value: String::new(),
            ink: Ink::Full,
            plain: false,
            reserve: None,
            clickable: false,
            grow: false,
            layouts: None,
            rect: Rect::ZERO,
            hover: Tween::new(0.0),
            pressed: false,
        }
    }

    pub fn label(mut self, label: &str) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn glyph(mut self, glyph: &str) -> Self {
        self.glyph = Some(glyph.into());
        self
    }

    pub fn plain(mut self) -> Self {
        self.plain = true;
        self
    }

    pub fn reserve(mut self, widest: &str) -> Self {
        self.reserve = Some(widest.into());
        self
    }

    pub fn clickable(mut self) -> Self {
        self.clickable = true;
        self
    }

    /// Забрать свободное место в ряду (заголовок окна): длинное обрежется.
    pub fn grow(mut self) -> Self {
        self.grow = true;
        self
    }

    /// Новое значение и его заметность. Пустое — ячейки не видно.
    pub fn set(&mut self, value: impl Into<String>, ink: Ink) {
        let value = value.into();
        if value != self.value || ink != self.ink {
            self.value = value;
            self.ink = ink;
            self.layouts = None;
        }
    }

    pub fn set_glyph(&mut self, glyph: Option<&str>) {
        if self.glyph.as_deref() != glyph {
            self.glyph = glyph.map(String::from);
            self.layouts = None;
        }
    }

    pub fn set_label(&mut self, label: Option<&str>) {
        if self.label.as_deref() != label {
            self.label = label.map(String::from);
            self.layouts = None;
        }
    }

    /// Точка (координаты поверхности) на ячейке? Для правой и средней
    /// кнопок, которые виджеты не получают.
    pub fn contains(&self, p: Point) -> bool {
        self.rect.contains(p)
    }

    /// Где ячейка нарисована в последний раз: от неё открывается меню.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    fn hidden(&self) -> bool {
        self.value.is_empty() && self.glyph.is_none()
    }

    fn ensure(&mut self, cx: &mut Cx) {
        if self.layouts.is_some() {
            return;
        }
        let c = cx.theme.colors.clone();
        let color = match self.ink {
            Ink::Full => c.text,
            Ink::Muted => c.text_muted,
            Ink::Faint => c.text_faint,
            Ink::Signal => c.signal,
        };
        let glyph = self
            .glyph
            .as_deref()
            .map(|g| cx.styled(g, TextStyle::SYMBOL.scale(1.35), color));
        let label = self
            .label
            .as_deref()
            .map(|l| cx.styled(l, TextStyle::LABEL, c.text_faint));
        let style = if self.plain {
            TextStyle::BODY.scale(0.95)
        } else {
            TextStyle::MONO.scale(0.9)
        };
        let value = cx.styled(&self.value, style, color);
        let reserve = self
            .reserve
            .as_deref()
            .map_or(0.0, |r| f64::from(cx.styled(r, style, color).width()));
        self.layouts = Some((glyph, label, value, reserve));
    }
}

impl Widget for Cell {
    fn kind(&self) -> &'static str {
        "cell"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.layouts = None;
    }
    fn grow(&self) -> Grow {
        if self.grow { Grow::X } else { Grow::NONE }
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        if self.hidden() {
            return (0.0, 0.0);
        }
        self.ensure(cx);
        let (glyph, label, value, reserve) = self.layouts.as_ref().expect("свёрстано");
        let mut w = PAD * 2.0;
        let mut h: f64 = 0.0;
        let mut parts = 0;
        for l in [glyph, label].into_iter().flatten() {
            w += f64::from(l.width());
            h = h.max(f64::from(l.height()));
            parts += 1;
        }
        if !self.value.is_empty() {
            w += f64::from(value.width()).max(*reserve);
            h = h.max(f64::from(value.height()));
            parts += 1;
        }
        w += GAP * f64::from((parts - 1).max(0));
        (w.ceil(), h.ceil() + 6.0)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        if self.hidden() {
            self.rect = Rect::ZERO;
            return;
        }
        self.rect = rect;
        self.ensure(cx);
        let hover = self.hover.value(cx.now);
        if hover > 0.0 && self.clickable {
            let c = cx.theme.colors.surface_hover.fade(hover);
            painter.fill(rect, cx.theme.shape.radius, c);
        }
        let (glyph, label, value, _) = self.layouts.as_ref().expect("свёрстано");
        let mid = rect.center().y;
        let mut x = rect.x0 + PAD;
        for l in [glyph, label].into_iter().flatten() {
            painter.text(l, x, mid - f64::from(l.height()) / 2.0);
            x += f64::from(l.width()) + GAP;
        }
        if !self.value.is_empty() {
            let right = rect.x1 - PAD;
            painter.clipped(Rect::new(x, rect.y0, right.max(x), rect.y1), |p| {
                p.text(value, x, mid - f64::from(value.height()) / 2.0);
            });
        }
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        let motion = cx.motion("cell", "hover", &self.id);
        match input {
            Input::Enter(_) => self.hover.go(1.0, &motion, cx.now),
            Input::Leave => {
                self.pressed = false;
                self.hover.go(0.0, &motion, cx.now);
            }
            Input::Press(_) => self.pressed = true,
            Input::Release(p) => {
                let clicked = std::mem::take(&mut self.pressed) && rect.contains(p);
                return (clicked && self.clickable).then_some(Response::Clicked);
            }
            Input::Scroll(steps) => return Some(Response::Changed(steps)),
            Input::Move(_) => {}
        }
        None
    }
    fn tracks_motion(&self) -> bool {
        // Подсветка — по входу и выходу, движение внутри ничего не меняет.
        false
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.hover.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(if self.clickable {
            Role::Button
        } else {
            Role::Label
        });
        let text = [self.label.as_deref(), Some(self.value.as_str())]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        node.set_label(text);
        if self.clickable {
            node.add_action(Action::Click);
        }
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &accesskit::ActionRequest) -> Option<Response> {
        (self.clickable && request.action == Action::Click).then_some(Response::Clicked)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
