//! Появление «построением»: знак программы проявляется и поворачивается, от
//! него к опорам — краям плашек, разделителям, кругам — идут построительные
//! линии, части проявляются вслед за ними, потом линии стираются.
//!
//! Время шагов — слоями анимаций: `construct.sign`, `construct.lines`,
//! `construct.items`, `construct.erase`; у одной поверхности — слоем с её
//! именем (`#launcher.lines`). Вид линий — `[construct]` темы, у каких
//! поверхностей оно вместо обычного проявления — `[appear]`.
//!
//! Здесь — только время и геометрия: сколько чего видно. Рисует [`crate::ui`]
//! (по своей раскладке) и экран блокировки (у него весь экран — один виджет).

use std::{f64::consts::PI, time::Duration};

use transmutatio::{Curve, Motion};
use vello_cpu::kurbo::{Arc, BezPath, Point, Rect, Shape, Stroke, Vec2};

use crate::{
    paint::Painter,
    theme::{Construct, Look, Rgba, Theme},
};

/// Больше линий — уже штриховка.
const MOST: usize = 48;
/// Линии ближе этого, точек, — одна.
const SAME: f64 = 2.0;
/// До края поверхности ближе этого — оси в ту сторону нет.
const NEAR: f64 = 60.0;
/// Самая короткая линия идёт не быстрее этой доли пути.
const SHORTEST: f64 = 0.12;

/// Шаги построения одной поверхности.
#[derive(Clone, Debug)]
pub struct Timing {
    sign: Motion,
    lines: Motion,
    items: Motion,
    erase: Motion,
    /// Когда пошли линии.
    lines_at: f64,
    look: Construct,
    ink: Rgba,
}

impl Timing {
    /// Построение поверхности `name`; `None` — она появляется обычно: так в
    /// теме или все шаги выключены.
    pub fn new(theme: &Theme, name: &str) -> Option<Self> {
        if theme.appear.look(name) != Look::Construct {
            return None;
        }
        let step = |what| theme.motion("construct", what, name);
        let look = theme.construct.clone();
        let sign = step("sign");
        let out = Self {
            lines_at: secs(sign.length()) * look.lines_start.clamp(0.0, 1.0),
            sign,
            lines: step("lines"),
            items: step("items"),
            erase: step("erase"),
            ink: look.color.unwrap_or(theme.colors.text),
            look,
        };
        (!out.length().is_zero()).then_some(out)
    }

    /// Насколько проявился знак.
    pub fn sign(&self, t: Duration) -> f64 {
        progress(&self.sign, secs(t))
    }

    /// На сколько знак ещё не довёрнут, в радианах.
    pub fn turn(&self, t: Duration) -> f64 {
        -self.look.turn.to_radians() * (1.0 - self.sign(t))
    }

    /// Какую долю пути прошли линии.
    pub fn travel(&self, t: Duration) -> f64 {
        progress(&self.lines, secs(t) - self.lines_at)
    }

    /// Насколько проявилась часть, до которой линии идут долю пути `at`.
    pub fn item(&self, t: Duration, at: f64) -> f64 {
        let reached = secs(self.lines.length()) * inverse(self.lines.curve, at);
        progress(&self.items, secs(t) - self.lines_at - reached)
    }

    /// Какая доля линий уже стёрта.
    fn erased(&self, t: Duration) -> f64 {
        progress(&self.erase, secs(t) - self.drawn())
    }

    /// Когда линии дошли до конца, секунды.
    fn drawn(&self) -> f64 {
        self.lines_at + secs(self.lines.length())
    }

    /// Когда проявились все части.
    pub fn settled(&self) -> Duration {
        Duration::from_secs_f64(self.drawn() + secs(self.items.length())).max(self.sign.length())
    }

    pub fn length(&self) -> Duration {
        Duration::from_secs_f64(self.drawn() + secs(self.erase.length())).max(self.settled())
    }

    /// Нарисовать линии `plan`.
    pub fn paint_lines(&self, painter: &mut Painter, plan: &Plan, t: Duration) {
        let (travel, erased) = (self.travel(t), self.erased(t));
        let ink = self.ink.fade(self.look.opacity.clamp(0.0, 1.0));
        let width = self.look.width.clamp(0.0, 10.0);
        if self.lines.length().is_zero() || travel <= 0.0 || erased >= 1.0 || width <= 0.0 {
            return;
        }
        let dash = [self.look.dash, self.look.gap].map(|d| d.clamp(0.0, 200.0));
        for guide in &plan.guides {
            let to = ((travel - guide.from) / (guide.to - guide.from)).clamp(0.0, 1.0);
            if to <= erased {
                continue;
            }
            let mut stroke = Stroke::new(width);
            if dash.iter().all(|d| *d > 0.0) {
                // Штрихи стоят на месте, пока линию стирают с начала.
                stroke = stroke.with_dashes(guide.shape.length() * erased, dash);
            }
            for path in guide.shape.part(erased, to) {
                painter.stroke_path(&path, stroke.clone(), ink);
            }
        }
    }
}

fn secs(d: Duration) -> f64 {
    d.as_secs_f64()
}

/// Доля шага, если он идёт `t` секунд (до начала — меньше нуля).
fn progress(motion: &Motion, t: f64) -> f64 {
    let length = secs(motion.length());
    if t < 0.0 {
        0.0
    } else if length <= 0.0 || t >= length {
        1.0
    } else {
        motion.curve.at(t / length).clamp(0.0, 1.0)
    }
}

/// Когда кривая доходит до доли `at`.
fn inverse(curve: Curve, at: f64) -> f64 {
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..20 {
        let mid = (lo + hi) / 2.0;
        if curve.at(mid) < at {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    hi
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Guided {
    Line(Point, Point),
    /// Круг: двумя дугами сверху вниз.
    Circle(Point, f64),
}

impl Guided {
    fn length(self) -> f64 {
        match self {
            Self::Line(a, b) => a.distance(b),
            Self::Circle(_, r) => PI * r,
        }
    }

    fn part(self, from: f64, to: f64) -> Vec<BezPath> {
        match self {
            Self::Line(a, b) => {
                let mut path = BezPath::new();
                path.move_to(a.lerp(b, from));
                path.line_to(a.lerp(b, to));
                vec![path]
            }
            Self::Circle(center, r) => [1.0, -1.0]
                .map(|side| {
                    let start = -PI / 2.0 + side * PI * from;
                    Arc::new(center, (r, r), start, side * PI * (to - from), 0.0).to_path(0.1)
                })
                .to_vec(),
        }
    }
}

/// Линия и какую долю общего пути она идёт.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Guide {
    shape: Guided,
    from: f64,
    to: f64,
}

/// Откуда и куда идут линии поверхности.
#[derive(Clone, Debug)]
pub struct Plan {
    origin: Point,
    area: Rect,
    /// До дальнего края от знака, по горизонтали и вертикали.
    reach: Vec2,
    guides: Vec<Guide>,
}

impl Plan {
    /// Линии от `origin` к опорам `supports`: оси через всю поверхность
    /// `area`, от них — к краям прямоугольников. Прямоугольник толщиной в
    /// линию — разделитель.
    pub fn new(origin: Point, area: Rect, supports: &[Rect]) -> Self {
        let far = |a: f64, b: f64| a.max(b).max(1.0);
        let reach = Vec2::new(
            far(origin.x - area.x0, area.x1 - origin.x),
            far(origin.y - area.y0, area.y1 - origin.y),
        );
        let mut plan = Self {
            origin,
            area,
            reach,
            guides: Vec::new(),
        };
        let ends = [
            (Point::new(origin.x, area.y1), area.y1 - origin.y),
            (Point::new(area.x1, origin.y), area.x1 - origin.x),
            (Point::new(origin.x, area.y0), origin.y - area.y0),
            (Point::new(area.x0, origin.y), origin.x - area.x0),
        ];
        for (end, distance) in ends {
            if distance > NEAR {
                plan.line(origin, end);
            }
        }
        for r in supports {
            if r.width() <= 0.0 || r.height() <= 0.0 {
                continue;
            }
            let c = r.center();
            if r.height() <= SAME {
                plan.across(c.y, r.x0, r.x1);
            } else if r.width() <= SAME {
                plan.down(c.x, r.y0, r.y1);
            } else {
                plan.across(r.y0 + 0.5, r.x0, r.x1);
                plan.across(r.y1 - 0.5, r.x0, r.x1);
                plan.down(r.x0 + 0.5, r.y0, r.y1);
                plan.down(r.x1 - 0.5, r.y0, r.y1);
            }
        }
        plan
    }

    /// Круг: дугами сверху вниз, долю пути от `from` до `to`.
    pub fn circle(&mut self, center: Point, radius: f64, from: f64, to: f64) {
        self.guides.push(Guide {
            shape: Guided::Circle(center, radius),
            from,
            to,
        });
    }

    /// Горизонталь на высоте `y`: от ближнего к знаку конца; знак над её
    /// серединой — в обе стороны.
    fn across(&mut self, y: f64, x0: f64, x1: f64) {
        let ox = self.origin.x;
        if ox > x0 + NEAR && ox < x1 - NEAR {
            self.line(Point::new(ox, y), Point::new(x0, y));
            self.line(Point::new(ox, y), Point::new(x1, y));
        } else if (x0 - ox).abs() <= (x1 - ox).abs() {
            self.line(Point::new(x0, y), Point::new(x1, y));
        } else {
            self.line(Point::new(x1, y), Point::new(x0, y));
        }
    }

    /// Вертикаль на `x`: от оси знака до дальнего конца.
    fn down(&mut self, x: f64, y0: f64, y1: f64) {
        let oy = self.origin.y;
        if oy > y0 && oy < y1 {
            self.line(Point::new(x, oy), Point::new(x, y0));
        }
        let end = if y1 > oy { y1 } else { y0 };
        self.line(Point::new(x, oy), Point::new(x, end));
    }

    fn line(&mut self, a: Point, b: Point) {
        let seen = Rect::from_points(a, b).inflate(0.5, 0.5);
        let apart = seen.x1 < self.area.x0
            || seen.x0 > self.area.x1
            || seen.y1 < self.area.y0
            || seen.y0 > self.area.y1;
        let same = |g: &Guide| match g.shape {
            Guided::Line(c, d) => a.distance(c) <= SAME && b.distance(d) <= SAME,
            Guided::Circle(..) => false,
        };
        if apart || a.distance(b) < 1.0 || self.guides.len() >= MOST || self.guides.iter().any(same)
        {
            return;
        }
        let from = self.at(a).min(1.0 - SHORTEST);
        self.guides.push(Guide {
            shape: Guided::Line(a, b),
            from,
            to: self.at(b).max(from + SHORTEST).min(1.0),
        });
    }

    /// Какую долю пути линии идут до точки: сначала по оси, потом вбок.
    pub fn at(&self, p: Point) -> f64 {
        let dx = (p.x - self.origin.x).abs() / self.reach.x;
        let dy = (p.y - self.origin.y).abs() / self.reach.y;
        ((dx + dy) / 2.0).clamp(0.0, 1.0)
    }

    /// До ближней к знаку точки прямоугольника.
    pub fn arrival(&self, r: Rect) -> f64 {
        self.at(self.nearest(r))
    }

    fn nearest(&self, r: Rect) -> Point {
        let o = self.origin;
        Point::new(
            o.x.max(r.x0).min(r.x1.max(r.x0)),
            o.y.max(r.y0).min(r.y1.max(r.y0)),
        )
    }

    /// Какая часть прямоугольника уже за линией, когда они прошли `travel`:
    /// широкое открывается вбок от знака, высокое — вниз и вверх.
    pub fn passed(&self, r: Rect, travel: f64) -> Rect {
        if travel >= 1.0 {
            return r.inflate(8.0, 8.0);
        }
        let near = self.nearest(r);
        let o = self.origin;
        let tall = r.height() > 100.0 && r.height() > self.area.height() * 0.6;
        // Чего не хватает по другой стороне, линия уже прошла.
        if tall {
            let gone = (near.x - o.x).abs() / self.reach.x;
            let far = (travel * 2.0 - gone).max(0.0) * self.reach.y;
            Rect::new(r.x0 - 8.0, o.y - far, r.x1 + 8.0, o.y + far)
        } else {
            let gone = (near.y - o.y).abs() / self.reach.y;
            let far = (travel * 2.0 - gone).max(0.0) * self.reach.x;
            Rect::new(o.x - far, r.y0 - 8.0, o.x + far, r.y1 + 8.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    fn theme(over: &str) -> Theme {
        Theme::parse(Some(over)).unwrap()
    }

    #[test]
    fn look_is_chosen_for_all_and_for_one_surface() {
        assert!(Timing::new(&theme(""), "settings").is_some());
        assert!(Timing::new(&theme(""), "launcher").is_none());
        let all = theme("[appear]\nstyle = \"construct\"\nsettings = \"fade\"");
        assert!(Timing::new(&all, "launcher").is_some());
        assert!(Timing::new(&all, "settings").is_none());
        let off = theme("[motion.construct]\nenabled = false");
        assert!(Timing::new(&off, "settings").is_none(), "обычное появление");
        let off = theme("[motion.default]\nenabled = false");
        assert!(Timing::new(&off, "settings").is_none());
    }

    #[test]
    fn steps_follow_one_another_and_end() {
        let t = Timing::new(&theme(""), "settings").unwrap();
        assert_eq!(
            (t.sign(MS(0)), t.travel(MS(0)), t.item(MS(0), 0.0)),
            (0.0, 0.0, 0.0)
        );
        let end = t.length();
        assert!(end > MS(400) && end < MS(1200), "{end:?}");
        assert!(t.settled() <= end);
        assert_eq!((t.sign(end), t.travel(end), t.erased(end)), (1.0, 1.0, 1.0));
        assert_eq!(t.item(t.settled(), 1.0), 1.0);
        assert_eq!(t.turn(end), 0.0);
        // Ближнее проявляется раньше дальнего.
        assert!(t.item(MS(330), 0.1) > t.item(MS(330), 0.8));
    }

    #[test]
    fn one_step_can_be_off() {
        let t = Timing::new(
            &theme("[motion.\"construct.lines\"]\nenabled = false"),
            "settings",
        );
        let t = t.unwrap();
        assert_eq!(t.travel(t.length()), 1.0);
        assert_eq!(t.item(t.settled(), 1.0), 1.0);
        let t = Timing::new(
            &theme("[motion.\"#settings.sign\"]\nduration = 0"),
            "settings",
        )
        .unwrap();
        assert_eq!((t.sign(MS(0)), t.turn(MS(0))), (1.0, 0.0));
    }

    #[test]
    fn lines_go_from_the_sign_to_the_supports() {
        let area = Rect::new(0.0, 0.0, 1000.0, 600.0);
        let card = Rect::new(300.0, 200.0, 500.0, 400.0);
        let plan = Plan::new(Point::new(20.0, 20.0), area, &[card, card]);
        // Две оси и четыре стороны; повтор опоры линий не добавил.
        assert_eq!(plan.guides.len(), 6);
        for g in &plan.guides {
            assert!(g.from >= 0.0 && g.to <= 1.0 && g.from < g.to, "{g:?}");
        }
        assert!(plan.arrival(card) < plan.at(Point::new(500.0, 400.0)));
        // Вбок от знака: сначала левая часть.
        let half = plan.passed(card, plan.at(Point::new(400.0, 200.0)));
        assert!((half.x1 - 400.0).abs() < 1.0, "{half:?}");
        assert!(plan.passed(card, 1.0).x1 > card.x1);
    }

    #[test]
    fn many_supports_do_not_become_hatching() {
        let area = Rect::new(0.0, 0.0, 2000.0, 2000.0);
        let rows: Vec<Rect> = (0..200)
            .map(|i| Rect::new(0.0, f64::from(i) * 10.0, 2000.0, f64::from(i) * 10.0 + 1.0))
            .collect();
        assert_eq!(
            Plan::new(Point::new(5.0, 5.0), area, &rows).guides.len(),
            MOST
        );
    }
}
