//! Виджеты раздела «Анимации»: строка слоя в списке и график кривой с
//! раскадровкой под ним.

use std::{any::Any, f64::consts::TAU, time::Duration};

use accesskit::{Action, ActionRequest, Node, Role};
use mercurius::{
    paint::Painter,
    text::TextStyle,
    theme::{Colors, Rgba},
    widget::{Cx, Grow, Input, Key, KeyName, Mods, Response, Widget, bounds},
};
use transmutatio::{Animation, Curve, Motion, Named, Tween};
use vello_cpu::kurbo::{BezPath, Circle, Point, Rect, Shape, Stroke};

use super::{
    motion::Figure,
    widgets::{centered_y, click, pressed},
};

/// Слой в списке: имя, справа длительность; ↑ — она из общего.
pub struct LayerRow {
    id: String,
    title: String,
    value: String,
    /// Общий слой стоит левее своих видов.
    root: bool,
    salted: bool,
    inherited: bool,
    selected: bool,
    hover: Tween,
}

impl LayerRow {
    pub fn new(id: &str, title: &str, value: &str) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            value: value.into(),
            root: false,
            salted: false,
            inherited: false,
            selected: false,
            hover: Tween::new(0.0),
        }
    }

    pub fn root(mut self, root: bool) -> Self {
        self.root = root;
        self
    }

    /// ◆ — выбрано в Соли.
    pub fn salted(mut self, salted: bool) -> Self {
        self.salted = salted;
        self
    }

    /// ↑ — своего нет, взято выше.
    pub fn inherited(mut self, inherited: bool) -> Self {
        self.inherited = inherited;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }
}

impl Widget for LayerRow {
    fn kind(&self) -> &'static str {
        "pick"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        let pad = cx.theme.shape.padding;
        (220.0, f64::from(cx.theme.font.size) * 1.4 + pad * 1.5)
    }
    fn grow(&self) -> Grow {
        Grow {
            x: true,
            shrink: true,
            ..Grow::NONE
        }
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = cx.theme.colors.clone();
        let pad = cx.theme.shape.padding;
        if self.selected {
            painter.fill(rect, 0.0, c.surface);
        } else {
            let shade = c.surface_hover.fade(self.hover.value(cx.now) * 0.6);
            painter.fill(rect, 0.0, shade);
        }
        let mark = match (self.salted, self.inherited) {
            (true, _) => "◆ ",
            (false, true) => "↑ ",
            _ => "",
        };
        let ink = if self.inherited && !self.salted {
            c.text_faint
        } else {
            c.text_muted
        };
        let value = cx.styled(&format!("{mark}{}", self.value), TextStyle::MONO, ink);
        let value_x = rect.x1 - pad * 1.5 - f64::from(value.width());
        painter.text(&value, value_x, centered_y(rect, &value));
        let strong = self.root || self.selected;
        let ink = if strong { c.text_strong } else { c.text };
        let title = cx.styled(&self.title, TextStyle::BODY, ink);
        let x = rect.x0 + pad * if self.root { 1.5 } else { 3.5 };
        let room = Rect::new(x, rect.y0, (value_x - pad).max(x), rect.y1);
        painter.clipped(room, |painter| {
            painter.text(&title, x, centered_y(rect, &title));
        });
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        click(&mut self.hover, cx, rect, input)
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.hover.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Button);
        node.set_label(self.title.clone());
        let from = if self.inherited {
            ", из общего"
        } else {
            ""
        };
        node.set_value(format!("{}{from}", self.value));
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
    /// Пробел — не выбор, а «проиграть» (его берёт само окно).
    fn key(&mut self, _: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        (pressed(key) && key.name == KeyName::Enter).then_some(Response::Clicked)
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Точка на графике, пока её не двигали: как на макете.
const START: f64 = 0.4;
const FRAMES: usize = 6;
const GAP: f64 = 12.0;

/// График кривой с точкой и раскадровка из шести кадров. Мышь ведёт точку,
/// пробел или щелчок по кадрам проигрывают анимацию в её настоящем темпе.
pub struct MotionView {
    id: String,
    /// Какой слой показан: сменился — точка на место.
    layer: String,
    motion: Motion,
    figure: Figure,
    /// Момент точки, от 0 до 1.
    at: f64,
    playing: Option<Animation>,
    pressed: bool,
    /// График пониже: в узком окне он стоит посреди списка.
    low: bool,
    graph_h: f64,
    label_h: f64,
    frame_h: f64,
}

impl MotionView {
    pub fn new(id: &str) -> Self {
        Self {
            id: id.into(),
            layer: String::new(),
            motion: Motion::default(),
            figure: Figure::Move,
            at: START,
            playing: None,
            pressed: false,
            low: false,
            graph_h: 0.0,
            label_h: 0.0,
            frame_h: 0.0,
        }
    }

    pub fn show(&mut self, layer: &str, motion: Motion, figure: Figure) {
        if self.layer != layer {
            self.layer = layer.into();
            self.at = START;
            self.playing = None;
        }
        self.motion = motion;
        self.figure = figure;
    }

    pub fn set_low(&mut self, low: bool) {
        self.low = low;
    }

    /// Проиграть с начала. Выключенную — нечего.
    pub fn play(&mut self, now: Duration) {
        let time = Motion {
            curve: Curve::Named(Named::Linear),
            ..self.motion
        };
        self.playing = time.start(now);
    }

    fn moment(&self, now: Duration) -> f64 {
        self.playing.map_or(self.at, |a| a.progress(now))
    }

    fn runs(&self) -> bool {
        !self.motion.length().is_zero()
    }

    fn graph(&self, rect: Rect) -> Rect {
        Rect::new(rect.x0, rect.y0, rect.x1, rect.y0 + self.graph_h)
    }

    /// Оси внутри рамки графика.
    fn plot(&self, rect: Rect) -> Rect {
        let g = self.graph(rect);
        Rect::new(g.x0 + 24.0, g.y0 + 28.0, g.x1 - 24.0, g.y1 - 44.0)
    }

    fn frames(&self, rect: Rect) -> [Rect; FRAMES] {
        let y0 = rect.y0 + self.graph_h + 20.0 + self.label_h + 8.0;
        let w = ((rect.width() - GAP * (FRAMES - 1) as f64) / FRAMES as f64).max(1.0);
        std::array::from_fn(|i| {
            let x = rect.x0 + i as f64 * (w + GAP);
            Rect::new(x, y0, x + w, y0 + self.frame_h)
        })
    }

    fn drag(&mut self, rect: Rect, p: Point) {
        let plot = self.plot(rect);
        if self.graph(rect).contains(p) && self.playing.is_none() {
            self.at = ((p.x - plot.x0) / plot.width().max(1.0)).clamp(0.0, 1.0);
        }
    }

    fn paint_graph(&self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        painter.stroke(self.graph(rect).inset(-0.5), radius, 1.0, c.line);
        let plot = self.plot(rect);
        let curve = self.motion.curve;
        let (low, high) = span(curve);
        let x = |t: f64| plot.x0 + t * plot.width();
        let y = |v: f64| plot.y1 - (v - low) / (high - low) * plot.height();
        let dots = || Stroke::new(1.0).with_dashes(0.0, [3.0, 3.0]);
        let line = |a: Point, b: Point| {
            let mut path = BezPath::new();
            path.move_to(a);
            path.line_to(b);
            path
        };
        for i in 1..4 {
            let part = f64::from(i) / 4.0;
            let v = line((x(part), plot.y0).into(), (x(part), plot.y1).into());
            let h = line((plot.x0, y(part)).into(), (plot.x1, y(part)).into());
            painter.stroke_path(&v, dots(), c.line);
            painter.stroke_path(&h, dots(), c.line);
        }
        // Проскок: где цель, если кривая заходит за неё.
        if high > 1.0 {
            let goal = line((plot.x0, y(1.0)).into(), (plot.x1, y(1.0)).into());
            painter.stroke_path(&goal, dots(), c.line_strong);
        }
        let straight = line((x(0.0), y(0.0)).into(), (x(1.0), y(1.0)).into());
        painter.stroke_path(&straight, dots(), c.line_strong);
        let mut axes = BezPath::new();
        axes.move_to((plot.x0, plot.y0));
        axes.line_to((plot.x0, plot.y1));
        axes.line_to((plot.x1, plot.y1));
        painter.stroke_path(&axes, Stroke::new(1.0), c.text_faint);

        let runs = self.runs();
        let ink = if runs { c.text_strong } else { c.text_faint };
        let points: Vec<Point> = (0..=96)
            .map(|i| f64::from(i) / 96.0)
            .map(|t| Point::new(x(t), y(curve.at(t))))
            .collect();
        painter.polyline(&points, 2.0, ink);

        let tag = |cx: &mut Cx, text: &str| cx.styled(text, TextStyle::LABEL, c.text_faint);
        let path = tag(cx, "путь");
        painter.text(
            &path,
            plot.x0 + 10.0,
            plot.y0 - f64::from(path.height()) - 4.0,
        );
        let zero = tag(cx, "0");
        painter.text(&zero, plot.x0, plot.y1 + 12.0);
        let end = if runs {
            format!("{} мс →", self.motion.duration.as_millis())
        } else {
            "выключена".into()
        };
        let end = tag(cx, &end);
        let end_x = plot.x1 - f64::from(end.width());
        painter.text(&end, end_x, plot.y1 + 12.0);

        if !runs {
            return;
        }
        let t = self.moment(cx.now);
        let p = curve.at(t);
        let dot = Point::new(x(t), y(p));
        for path in [
            line((plot.x0, dot.y).into(), dot),
            line(dot, (dot.x, plot.y1).into()),
        ] {
            painter.stroke_path(&path, dots(), c.text_muted);
        }
        painter.fill_path(&Circle::new(dot, 4.5).to_path(0.1), c.accent);
        let ms = (self.motion.duration.as_secs_f64() * 1000.0 * t).round();
        let text = format!("{ms} мс · {:.0} % пути", p * 100.0);
        let text = cx.styled(&text, TextStyle::LABEL, c.text_muted);
        // Подпись — справа снизу от точки, а у края — слева.
        let w = f64::from(text.width());
        let tx = if dot.x + 14.0 + w > plot.x1 {
            dot.x - 14.0 - w
        } else {
            dot.x + 14.0
        };
        let ty = (dot.y + 8.0).min(plot.y1 - f64::from(text.height()) - 4.0);
        painter.text(&text, tx.max(plot.x0 + 6.0), ty);
    }

    fn paint_frames(&self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = cx.theme.colors.clone();
        let radius = cx.theme.shape.radius;
        let title = cx.styled(
            "раскадровка · проиграть — пробел",
            TextStyle::LABEL,
            c.text_faint,
        );
        let frames = self.frames(rect);
        painter.clipped(rect, |painter| {
            painter.text(&title, rect.x0, rect.y0 + self.graph_h + 20.0);
        });
        let last = (FRAMES - 1) as f64;
        let near = (self.moment(cx.now) * last).round() as usize;
        let ms = self.motion.duration.as_secs_f64() * 1000.0;
        for (i, frame) in frames.into_iter().enumerate() {
            let t = i as f64 / last;
            painter.fill(frame, radius, c.background);
            let edge = if i == near && self.runs() {
                c.text_muted
            } else {
                c.line
            };
            painter.stroke(frame.inset(-0.5), radius, 1.0, edge);
            let p = self.motion.curve.at(t);
            painter.clipped(frame, |painter| {
                draw_figure(painter, frame, self.figure, p, &c);
            });
            let text = if i == 0 {
                "0".into()
            } else {
                format!("{:.0} мс", ms * t)
            };
            let text = cx.styled(&text, TextStyle::LABEL, c.text_faint);
            painter.clipped(
                Rect::new(frame.x0, frame.y1, frame.x1, rect.y1),
                |painter| {
                    painter.text(&text, frame.x0, frame.y1 + 8.0);
                },
            );
        }
    }
}

/// Низ и верх графика: путь, который проскакивает, выше единицы.
fn span(curve: Curve) -> (f64, f64) {
    (0..=48)
        .map(|i| curve.at(f64::from(i) / 48.0))
        .fold((0.0, 1.0), |(low, high): (f64, f64), v| {
            (low.min(v), high.max(v))
        })
}

/// Фигура в кадре: где она и насколько видна, когда пройдено `p` пути.
fn figure(frame: Rect, figure: Figure, p: f64) -> (Rect, f64) {
    let (w, h) = (frame.width() * 0.7, frame.height() * 0.66);
    let center = frame.center();
    let at = |dx: f64, dy: f64, w: f64, h: f64| {
        Rect::from_center_size((center.x + dx, center.y + dy), (w, h))
    };
    let shown = p.clamp(0.0, 1.0);
    // Как у окон Alchemist: появляется из 0,86 своего размера.
    let zoom = |p: f64| 0.86 + 0.14 * p;
    match figure {
        Figure::Appear => (at(0.0, 0.0, w * zoom(p), h * zoom(p)), shown),
        Figure::Vanish => {
            let left = 1.0 - p;
            (at(0.0, 0.0, w * zoom(left), h * zoom(left)), 1.0 - shown)
        }
        Figure::Move => {
            let (w, way) = (w * 0.45, frame.width() * 0.42);
            (at(way * (p - 0.5), 0.0, w, h * 0.8), 1.0)
        }
        Figure::Resize => {
            let now = w * (0.4 + 0.6 * p);
            (at((now - w) / 2.0, 0.0, now, h), 1.0)
        }
        Figure::Slide => (at(0.0, frame.height() * (1.0 - p), w, h), 1.0),
        Figure::Fade => (at(0.0, 0.0, w, h), shown),
        Figure::Shake => {
            let dx = frame.width() * 0.12 * (p * 3.0 * TAU).sin() * (1.0 - shown);
            (at(dx, 0.0, w, h), 1.0)
        }
    }
}

fn draw_figure(painter: &mut Painter, frame: Rect, kind: Figure, p: f64, c: &Colors) {
    // Откуда ушло или куда придёт — пунктиром.
    let ghost = match kind {
        Figure::Vanish => figure(frame, kind, 0.0).0,
        Figure::Appear | Figure::Fade => figure(frame, kind, 1.0).0,
        _ => figure(frame, kind, 0.0).0,
    };
    let dots = Stroke::new(1.0).with_dashes(0.0, [2.0, 3.0]);
    if kind != Figure::Slide {
        painter.stroke_path(&ghost.to_path(0.1), dots, c.line);
    } else {
        // Прежний стол уходит, новый — следом.
        let old = figure(frame, kind, 1.0).0;
        let up = frame.height() * p;
        let old = Rect::new(old.x0, old.y0 - up, old.x1, old.y1 - up);
        painter.stroke(old, 0.0, 1.0, c.text_faint);
    }
    let (rect, shown) = figure(frame, kind, p);
    let ink: Rgba = c.text_strong.fade(shown);
    painter.fill(rect, 0.0, c.card.fade(shown));
    painter.stroke(rect, 0.0, 1.0, ink);
}

impl Widget for MotionView {
    fn kind(&self) -> &'static str {
        "motion"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, cx: &mut Cx) -> (f64, f64) {
        self.label_h = f64::from(cx.theme.font.size) * 1.1;
        self.graph_h = if self.low { 190.0 } else { 280.0 };
        self.frame_h = 64.0;
        let h = self.graph_h + 20.0 + self.label_h + 8.0 + self.frame_h + 8.0 + self.label_h;
        (320.0, h)
    }
    fn grow(&self) -> Grow {
        Grow {
            x: true,
            shrink: true,
            ..Grow::NONE
        }
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        self.paint_graph(cx, painter, rect);
        self.paint_frames(cx, painter, rect);
    }
    fn input(&mut self, cx: &mut Cx, rect: Rect, input: Input) -> Option<Response> {
        match input {
            Input::Enter(p) | Input::Move(p) => self.drag(rect, p),
            Input::Press(p) => self.pressed = p.y > self.graph(rect).y1,
            Input::Release(p) => {
                let pressed = std::mem::take(&mut self.pressed);
                if pressed && rect.contains(p) {
                    self.play(cx.now);
                }
            }
            _ => {}
        }
        None
    }
    fn animating(&mut self, now: Duration) -> bool {
        if self.playing.is_some_and(|a| a.done(now)) {
            self.playing = None;
            self.at = 1.0;
        }
        self.playing.is_some()
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Button);
        node.set_label("Проиграть анимацию");
        node.add_action(Action::Click);
        node.set_bounds(bounds(rect));
        node
    }
    fn action(&mut self, cx: &mut Cx, request: &ActionRequest) -> Option<Response> {
        if request.action == Action::Click {
            self.play(cx.now);
        }
        None
    }
    fn focusable(&self) -> bool {
        true
    }
    fn key(&mut self, cx: &mut Cx, _: Rect, key: &Key) -> Option<Response> {
        let step = match key.name {
            _ if key.mods != Mods::default() => return None,
            KeyName::Left => -0.02,
            KeyName::Right => 0.02,
            KeyName::Enter | KeyName::Space => {
                self.play(cx.now);
                return None;
            }
            _ => return None,
        };
        self.playing = None;
        self.at = (self.at + step).clamp(0.0, 1.0);
        None
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plays_in_its_own_time_and_stops() {
        let ms = Duration::from_millis;
        let mut view = MotionView::new("v");
        let motion = Motion {
            duration: ms(200),
            slowdown: 2.0,
            ..Motion::default()
        };
        view.show("open", motion, Figure::Appear);
        assert_eq!(view.moment(ms(0)), START);
        view.play(ms(1000));
        assert!((view.moment(ms(1200)) - 0.5).abs() < 1e-9, "с замедлением");
        assert!(view.animating(ms(1399)));
        assert!(!view.animating(ms(1400)), "дальше кадров нет");
        assert_eq!(view.moment(ms(1500)), 1.0);
        // Та же пересборка точку не трогает, другой слой — на место.
        view.show("open", motion, Figure::Appear);
        assert_eq!(view.moment(ms(1500)), 1.0);
        view.show("close", motion, Figure::Vanish);
        assert_eq!(view.moment(ms(1500)), START);
        let off = Motion {
            enabled: false,
            ..motion
        };
        view.show("close", off, Figure::Vanish);
        view.play(ms(2000));
        assert!(!view.animating(ms(2000)), "выключенную не проиграть");
    }

    #[test]
    fn figures_start_and_end_where_they_should() {
        let frame = Rect::new(0.0, 0.0, 100.0, 64.0);
        for kind in [Figure::Appear, Figure::Fade] {
            assert_eq!(figure(frame, kind, 0.0).1, 0.0);
            assert_eq!(figure(frame, kind, 1.0).1, 1.0);
        }
        assert_eq!(figure(frame, Figure::Vanish, 1.0).1, 0.0);
        let center = |kind, p| figure(frame, kind, p).0.center();
        assert!(center(Figure::Move, 0.0).x < 50.0);
        assert!(center(Figure::Move, 1.0).x > 50.0);
        assert!((center(Figure::Shake, 1.0).x - 50.0).abs() < 1e-9);
        assert_eq!(center(Figure::Slide, 1.0).y, 32.0);
        let spring = Curve::Spring(transmutatio::Spring { spring: 0.5 });
        assert!(span(spring).1 > 1.0, "проскок помещается на график");
        assert_eq!(span(Curve::default()), (0.0, 1.0));
    }
}
