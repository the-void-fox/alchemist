//! Виджеты, нужные только настройкам: знак-кнопка ↺, выбор шрифта, закреплённое
//! в Nix, карточка стадии, строка раздела слева.

use std::{any::Any, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role};
use mercurius::{
    paint::Painter,
    text::TextStyle,
    theme::{Colors, Rgba, Stage},
    widget::{Cx, Grow, Input, Key, KeyName, Mods, Response, Widget, bounds},
};
use parley::Layout;
use transmutatio::Tween;
use vello_cpu::kurbo::{BezPath, Cap, Circle, Join, Point, Rect, RoundedRect, Shape, Stroke};

/// Ширина выбора справа в строке.
pub const CONTROL_W: f64 = 280.0;

/// Enter и пробел нажимают.
pub fn pressed(key: &Key) -> bool {
    key.mods == Mods::default() && matches!(key.name, KeyName::Enter | KeyName::Space)
}

/// Общее: подсветка под мышью и щелчок.
pub fn click(hover: &mut Tween, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
    let motion = cx.motion("pick", "hover", "");
    match input {
        Input::Enter(_) => hover.go(1.0, &motion, cx.now),
        Input::Leave => hover.go(0.0, &motion, cx.now),
        Input::Release(p) if rect.contains(p) => return Some(Response::Clicked),
        _ => {}
    }
    None
}

pub fn centered_y(rect: Rect, layout: &Layout<Rgba>) -> f64 {
    rect.y0 + (rect.height() - f64::from(layout.height())) / 2.0
}

/// Знак-кнопка без подложки: ↺ справа в строке. Выключенная невидима.
pub struct GlyphButton {
    id: String,
    glyph: &'static str,
    label: String,
    enabled: bool,
    hover: Tween,
    layout: Option<Layout<Rgba>>,
}

impl GlyphButton {
    pub fn new(id: &str, glyph: &'static str, label: &str, enabled: bool) -> Self {
        Self {
            id: id.into(),
            glyph,
            label: label.into(),
            enabled,
            hover: Tween::new(0.0),
            layout: None,
        }
    }

    fn ensure(&mut self, cx: &mut Cx) -> &Layout<Rgba> {
        let glyph = self.glyph;
        let color = cx.theme.colors.text;
        self.layout
            .get_or_insert_with(|| cx.styled(glyph, TextStyle::SYMBOL.scale(1.0), color))
    }
}

impl Widget for GlyphButton {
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
        let pad = cx.theme.shape.padding;
        let layout = self.ensure(cx);
        let side = f64::from(layout.height().ceil()).max(f64::from(layout.width().ceil())) + pad;
        (side, side)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        if !self.enabled {
            return;
        }
        let c = &cx.theme.colors;
        let color = c.text_muted.mix(c.text_strong, self.hover.value(cx.now));
        let glyph = self.glyph;
        let layout = cx.styled(glyph, TextStyle::SYMBOL.scale(1.0), color);
        let x = rect.x0 + (rect.width() - f64::from(layout.width())) / 2.0;
        painter.text(&layout, x, centered_y(rect, &layout));
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        if !self.enabled {
            return None;
        }
        click(&mut self.hover, cx, rect, input)
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.hover.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Button);
        node.set_label(self.label.clone());
        if self.enabled {
            node.add_action(Action::Click);
        }
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &ActionRequest) -> Option<Response> {
        (self.enabled && request.action == Action::Click).then_some(Response::Clicked)
    }
    fn focusable(&self) -> bool {
        self.enabled
    }
    fn key(&mut self, _: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        (self.enabled && pressed(key)).then_some(Response::Clicked)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Поле выбора шрифта: название показано своим шрифтом. Закрытое — со
/// стрелкой; в раскрытом списке такие же поля, выбранное — с рамкой.
pub struct Pick {
    id: String,
    text: String,
    family: String,
    chosen: bool,
    arrow: bool,
    hover: Tween,
    layout: Option<Layout<Rgba>>,
}

impl Pick {
    /// `family` — шрифт, которым написано `text`.
    pub fn new(id: &str, text: &str, family: &str, arrow: bool, chosen: bool) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            family: family.into(),
            chosen,
            arrow,
            hover: Tween::new(0.0),
            layout: None,
        }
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
        let pad = cx.theme.shape.padding;
        let color = cx.theme.colors.text;
        let size = cx.theme.font.size;
        let layout = cx.fonts.layout(&self.text, &self.family, size, color, None);
        (CONTROL_W, f64::from(layout.height().ceil()) + pad * 3.0)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        let pad = cx.theme.shape.padding;
        let size = cx.theme.font.size;
        let fill = c.surface.mix(c.surface_hover, self.hover.value(cx.now));
        painter.fill(rect, radius, fill);
        if self.chosen {
            painter.stroke(rect.inset(-0.5), radius, 1.0, c.accent);
        }
        if self.layout.is_none() {
            self.layout =
                Some(
                    cx.fonts
                        .layout(&self.text, &self.family, size, c.text_strong, None),
                );
        }
        let mut room = Rect::new(rect.x0 + pad * 2.0, rect.y0, rect.x1 - pad, rect.y1);
        if self.arrow {
            let arrow = cx.styled("▾", TextStyle::TAG, c.text_muted);
            let x = rect.x1 - pad * 2.0 - f64::from(arrow.width());
            painter.text(&arrow, x, centered_y(rect, &arrow));
            room.x1 = x - pad;
        }
        if let Some(layout) = &self.layout {
            let y = centered_y(rect, layout);
            if f64::from(layout.width()) <= room.width() {
                painter.text(layout, room.x0, y);
            } else {
                // Длинное имя обрезается у края, а не вылезает из поля.
                painter.clipped(room, |painter| painter.text(layout, room.x0, y));
            }
        }
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        click(&mut self.hover, cx, rect, input)
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.hover.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Button);
        node.set_label(self.text.clone());
        node.add_action(Action::Click);
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &ActionRequest) -> Option<Response> {
        (request.action == Action::Click).then_some(Response::Clicked)
    }
    fn focusable(&self) -> bool {
        true
    }
    fn key(&mut self, _: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        pressed(key).then_some(Response::Clicked)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Закреплённое в Nix: значение бледно в рамке пунктиром, справа ⊣.
/// Не меняется.
pub struct Locked {
    id: String,
    text: String,
    /// Шрифт значения; без него — моноширинный из темы.
    family: Option<String>,
}

impl Locked {
    pub fn new(id: &str, text: &str, family: Option<&str>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
            family: family.map(str::to_owned),
        }
    }

    fn layout(&self, cx: &mut Cx, color: Rgba) -> Layout<Rgba> {
        match &self.family {
            Some(family) => {
                let size = cx.theme.font.size;
                cx.fonts.layout(&self.text, family, size, color, None)
            }
            None => cx.styled(&self.text, TextStyle::MONO, color),
        }
    }
}

impl Widget for Locked {
    fn kind(&self) -> &'static str {
        "locked"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let pad = cx.theme.shape.padding;
        let layout = self.layout(cx, Rgba::default());
        (CONTROL_W, f64::from(layout.height().ceil()) + pad * 3.0)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        let pad = cx.theme.shape.padding;
        let path = RoundedRect::from_rect(rect.inset(-0.5), radius).to_path(0.1);
        let dashed = Stroke::new(1.0).with_dashes(0.0, [3.0, 3.0]);
        painter.stroke_path(&path, dashed, c.line_strong);
        let layout = self.layout(cx, c.text_faint);
        let lock = cx.styled("⊣", TextStyle::SYMBOL.scale(0.9), c.text_muted);
        let x = rect.x1 - pad * 2.0 - f64::from(lock.width());
        // Длинное значение (список) обрезается перед замком.
        let room = Rect::new(rect.x0, rect.y0, x - pad, rect.y1);
        painter.clipped(room, |p| {
            p.text(&layout, rect.x0 + pad * 2.0, centered_y(rect, &layout));
        });
        painter.text(&lock, x, centered_y(rect, &lock));
    }
    fn tracks_motion(&self) -> bool {
        false
    }
    fn tracks_hover(&self) -> bool {
        false
    }
    fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
        None
    }
    fn animating(&mut self, _: Duration) -> bool {
        false
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Label);
        node.set_value(format!("{} (закреплено в Nix)", self.text));
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Карточка стадии в палитре самой стадии.
pub struct StageCard {
    id: String,
    stage: Stage,
    palette: Colors,
    current: bool,
    locked: bool,
    hover: Tween,
}

impl StageCard {
    pub fn new(id: &str, stage: Stage, current: bool, locked: bool) -> Self {
        Self {
            id: id.into(),
            stage,
            palette: stage.palette(),
            current,
            locked,
            hover: Tween::new(0.0),
        }
    }

    fn number(&self) -> &'static str {
        match self.stage {
            Stage::Nigredo => "I",
            Stage::Albedo => "II",
            Stage::Citrinitas => "III",
            Stage::Rubedo => "IV",
        }
    }

    fn name(&self) -> &'static str {
        match self.stage {
            Stage::Nigredo => "Нигредо",
            Stage::Albedo => "Альбедо",
            Stage::Citrinitas => "Цитринитас",
            Stage::Rubedo => "Рубедо",
        }
    }
}

impl Widget for StageCard {
    fn kind(&self) -> &'static str {
        "pick"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        (200.0, 210.0 * f64::from(cx.theme.font.size) / 13.0)
    }
    fn grow(&self) -> Grow {
        Grow {
            x: true,
            shrink: true,
            ..Grow::NONE
        }
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let p = self.palette.clone();
        let radius = cx.theme.shape.radius;
        let pad = cx.theme.shape.padding * 2.5;
        let hover = self.hover.value(cx.now);
        let name = self.name();
        let sub = format!("{} · {}", self.number(), self.stage.title());
        let name = cx.styled(name, TextStyle::DISPLAY.scale(1.8), p.text_strong);
        let sub = cx.styled(&sub, TextStyle::LABEL, p.text_faint);
        let now_label = self
            .current
            .then(|| cx.styled("◆ сейчас", TextStyle::LABEL, p.text_strong));
        let locked = self.locked;
        painter.clipped(rect, |painter| {
            painter.faded(if locked { 0.55 } else { 1.0 }, |painter| {
                painter.fill(rect, radius, p.background);
                let edge = if self.current {
                    p.text_strong
                } else {
                    p.line_strong.mix(p.text_muted, hover)
                };
                let path = RoundedRect::from_rect(rect.inset(-0.5), radius).to_path(0.1);
                let stroke = if locked {
                    Stroke::new(1.0).with_dashes(0.0, [3.0, 3.0])
                } else {
                    Stroke::new(1.0)
                };
                painter.stroke_path(&path, stroke, edge);
                // Знак: треугольник в круге.
                let r = 22.0;
                let center = Point::new(rect.x0 + pad + r, rect.y0 + pad + r);
                painter.stroke_path(
                    &Circle::new(center, r).to_path(0.1),
                    Stroke::new(1.0),
                    p.line_strong,
                );
                let mut tri = BezPath::new();
                tri.move_to((center.x, center.y - r * 0.5));
                tri.line_to((center.x + r * 0.5, center.y + r * 0.4));
                tri.line_to((center.x - r * 0.5, center.y + r * 0.4));
                tri.close_path();
                painter.stroke_path(
                    &tri,
                    Stroke::new(1.5)
                        .with_caps(Cap::Round)
                        .with_join(Join::Round),
                    p.text_strong,
                );
                if let Some(label) = &now_label {
                    let x = rect.x1 - pad - f64::from(label.width());
                    painter.text(label, x, rect.y0 + pad);
                }
                let bottom = rect.y1 - pad;
                // Полоски палитры, подпись, название — снизу вверх.
                let swatches = [p.surface_pressed, p.text_muted, p.text_strong, p.signal];
                let mut x = rect.x0 + pad;
                for color in swatches {
                    painter.fill(Rect::new(x, bottom - 3.0, x + 28.0, bottom), 0.0, color);
                    x += 32.0;
                }
                let sub_y = bottom - 3.0 - 14.0 - f64::from(sub.height());
                painter.text(&sub, rect.x0 + pad, sub_y);
                painter.text(&name, rect.x0 + pad, sub_y - 4.0 - f64::from(name.height()));
            })
        });
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        if self.locked {
            return None;
        }
        click(&mut self.hover, cx, rect, input)
    }
    fn supports(&self, rect: Rect) -> Vec<Rect> {
        vec![rect]
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.hover.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Button);
        node.set_label(format!("{}, {}", self.name(), self.stage.title()));
        node.add_action(Action::Click);
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &ActionRequest) -> Option<Response> {
        (!self.locked && request.action == Action::Click).then_some(Response::Clicked)
    }
    fn focusable(&self) -> bool {
        !self.locked
    }
    fn key(&mut self, _: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        (!self.locked && pressed(key)).then_some(Response::Clicked)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Раздел в списке слева: знак, название, «◆ N». Бледный — без щелчка.
pub struct NavItem {
    id: String,
    glyph: &'static str,
    title: &'static str,
    count: usize,
    selected: bool,
    enabled: bool,
    hover: Tween,
}

impl NavItem {
    pub fn new(
        id: &str,
        glyph: &'static str,
        title: &'static str,
        count: usize,
        selected: bool,
        enabled: bool,
    ) -> Self {
        Self {
            id: id.into(),
            glyph,
            title,
            count,
            selected,
            enabled,
            hover: Tween::new(0.0),
        }
    }
}

impl Widget for NavItem {
    fn kind(&self) -> &'static str {
        "pick"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let pad = cx.theme.shape.padding;
        let line = f64::from(cx.theme.font.size) * 1.4;
        (160.0, line + pad * 2.5)
    }
    fn grow(&self) -> Grow {
        Grow::X
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = cx.theme.colors.clone();
        let pad = cx.theme.shape.padding;
        if self.selected {
            painter.fill(rect, 0.0, c.surface);
            painter.fill(
                Rect::new(rect.x0, rect.y0, rect.x0 + 2.0, rect.y1),
                0.0,
                c.accent,
            );
        } else if self.enabled {
            let shade = c.surface_hover.fade(self.hover.value(cx.now) * 0.6);
            painter.fill(rect, 0.0, shade);
        }
        let ink = match (self.enabled, self.selected) {
            (false, _) => c.text_faint,
            (true, true) => c.text_strong,
            (true, false) => c.text,
        };
        let glyph_ink = if self.enabled {
            c.text_muted
        } else {
            c.text_faint
        };
        // Знак — в ячейке постоянной ширины, чтобы названия стояли ровно.
        let cell = f64::from(cx.theme.font.size) * 2.0;
        let glyph = cx.styled(self.glyph, TextStyle::SYMBOL.scale(1.3), glyph_ink);
        let gx = rect.x0 + pad * 2.0 + (cell - f64::from(glyph.width())) / 2.0;
        painter.text(&glyph, gx, centered_y(rect, &glyph));
        let title = cx.styled(self.title, TextStyle::BODY, ink);
        painter.text(
            &title,
            rect.x0 + pad * 2.0 + cell + pad,
            centered_y(rect, &title),
        );
        if self.count > 0 {
            let count = cx.styled(&format!("◆ {}", self.count), TextStyle::TAG, c.text_muted);
            let x = rect.x1 - pad * 1.5 - f64::from(count.width());
            painter.text(&count, x, centered_y(rect, &count));
        }
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        if !self.enabled {
            return None;
        }
        click(&mut self.hover, cx, rect, input)
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.hover.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Button);
        node.set_label(self.title);
        if self.enabled {
            node.add_action(Action::Click);
        }
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, _: &mut Cx, request: &ActionRequest) -> Option<Response> {
        (self.enabled && request.action == Action::Click).then_some(Response::Clicked)
    }
    fn focusable(&self) -> bool {
        self.enabled
    }
    fn key(&mut self, _: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        (self.enabled && pressed(key)).then_some(Response::Clicked)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}
