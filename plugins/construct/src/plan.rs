//! Время и геометрия: какие линии, докуда дошли и что уже открыто. То же
//! «построение», что у программ Mercurius (`mercurius::construct`): оси от
//! начала до краёв окна, от них — стороны до углов, окно проявляется вслед.

use alchemist_api::{Effect, Rect, Uniform};
use transmutatio::Curve;

/// Самая короткая линия идёт не быстрее этой доли пути.
const SHORTEST: f32 = 0.12;
const LINES: [&str; 12] = [
    "line[0]", "line[1]", "line[2]", "line[3]", "line[4]", "line[5]", "line[6]", "line[7]",
    "line[8]", "line[9]", "line[10]", "line[11]",
];
const RUNS: [&str; 12] = [
    "run[0]", "run[1]", "run[2]", "run[3]", "run[4]", "run[5]", "run[6]", "run[7]", "run[8]",
    "run[9]", "run[10]", "run[11]",
];

type Dot = [f32; 2];

/// Вид линий и время шагов, мс.
#[derive(Clone, Copy, Debug)]
pub struct Pen {
    pub width: f32,
    pub dash: f32,
    pub gap: f32,
    pub opacity: f32,
    pub overshoot: f32,
    pub soft: f32,
    pub ink: [f32; 4],
    pub lines: f32,
    pub items: f32,
    pub erase: f32,
    pub curve: Curve,
}

impl Pen {
    /// Всё вместе, мс: окно проявляется и линии стираются разом.
    pub fn length(&self) -> f32 {
        self.lines + self.items.max(self.erase)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Line {
    a: Dot,
    b: Dot,
    /// Доля общего пути в начале и в конце.
    from: f32,
    to: f32,
}

/// Линии к краям `plate` от точки `origin`; за углы — на `overshoot`.
fn lines(origin: Dot, plate: Rect, overshoot: f32) -> Vec<Line> {
    let (x0, y0) = (plate.x as f32, plate.y as f32);
    let (x1, y1) = (x0 + plate.w as f32, y0 + plate.h as f32);
    let (l, t, r, b) = (
        x0 - overshoot,
        y0 - overshoot,
        x1 + overshoot,
        y1 + overshoot,
    );
    let [ox, oy] = origin;
    let reach = reach(origin, plate);
    let mut all = Vec::new();
    let mut add = |a: Dot, b: Dot| {
        if (a[0] - b[0]).abs() + (a[1] - b[1]).abs() < 1.0 {
            return;
        }
        let from = at(origin, reach, a).min(1.0 - SHORTEST);
        let to = at(origin, reach, b).max(from + SHORTEST).min(1.0);
        all.push(Line { a, b, from, to });
    };
    for x in [l, r] {
        add(origin, [x, oy]);
        for y in [y0, y1] {
            add([ox, y], [x, y]);
        }
    }
    for y in [t, b] {
        add(origin, [ox, y]);
        for x in [x0, x1] {
            add([x, oy], [x, y]);
        }
    }
    all
}

/// До дальнего края от начала, по горизонтали и вертикали.
fn reach([ox, oy]: Dot, plate: Rect) -> Dot {
    let far = |o: f32, at: i32, size: i32| {
        let (a, b) = (at as f32, (at + size) as f32);
        (o - a).abs().max((b - o).abs()).max(1.0)
    };
    [far(ox, plate.x, plate.w), far(oy, plate.y, plate.h)]
}

/// Какую долю пути линии идут до точки: по оси, потом вбок.
fn at(origin: Dot, reach: Dot, p: Dot) -> f32 {
    let away = |i: usize| (p[i] - origin[i]).abs() / reach[i];
    ((away(0) + away(1)) / 2.0).clamp(0.0, 1.0)
}

fn step(t: f32, length: f32) -> f32 {
    if length > 0.0 {
        (t / length).clamp(0.0, 1.0)
    } else if t < 0.0 {
        0.0
    } else {
        1.0
    }
}

/// Кадр в момент `t`, мс.
pub fn frame(t: f32, origin: Dot, plate: Rect, pen: &Pen) -> Effect {
    // Концы — ровно: у Безье они бывают с погрешностью.
    let curve = |q: f32| {
        if q <= 0.0 || q >= 1.0 {
            q
        } else {
            (pen.curve.at(f64::from(q)) as f32).clamp(0.0, 1.0)
        }
    };
    let travel = curve(step(t, pen.lines));
    let erased = curve(step(t - pen.lines, pen.erase));
    let shown = step(t - pen.lines, pen.items);
    let soft = pen.soft.max(0.001);
    // Окно отстаёт от линий на мягкий край, потом догоняет.
    let front = travel + shown * soft;

    let mut runs = Vec::new();
    if travel > 0.0 && erased < 1.0 {
        for line in lines(origin, plate, pen.overshoot) {
            let to = step(travel - line.from, line.to - line.from);
            if to <= erased {
                continue;
            }
            let size = (line.a[0] - line.b[0]).hypot(line.a[1] - line.b[1]);
            runs.push((line, [size * erased, size * to]));
        }
    }
    let mut uniforms: Vec<(&'static str, Uniform)> = Vec::new();
    for (i, (name, run)) in LINES.iter().zip(RUNS).enumerate() {
        let (line, part) = runs
            .get(i)
            .map_or(([0.0; 4], [0.0; 2]), |(Line { a, b, .. }, part)| {
                ([a[0], a[1], b[0], b[1]], *part)
            });
        uniforms.push((name, line.into()));
        uniforms.push((run, part.into()));
    }
    let [rx, ry] = reach(origin, plate);
    uniforms.push(("lines", (runs.len() as f32).into()));
    uniforms.push(("pen", [pen.width, pen.dash, pen.gap, pen.opacity].into()));
    uniforms.push(("ink", pen.ink.into()));
    uniforms.push(("origin", [origin[0], origin[1], rx, ry].into()));
    uniforms.push(("front", [front, soft].into()));
    let area = if runs.is_empty() {
        Rect::default()
    } else {
        plate.shrink(-(pen.overshoot + pen.width).ceil() as i32 - 1)
    };
    Effect {
        shader: include_str!("lines.glsl"),
        uniforms,
        area,
        content: front > 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLATE: Rect = Rect::new(100, 50, 800, 600);

    fn pen() -> Pen {
        Pen {
            width: 1.0,
            dash: 4.0,
            gap: 5.0,
            opacity: 0.3,
            overshoot: 12.0,
            soft: 0.3,
            ink: [1.0; 4],
            lines: 400.0,
            items: 200.0,
            erase: 250.0,
            curve: Curve::Bezier([0.0, 0.0, 1.0, 1.0]),
        }
    }

    fn number(effect: &Effect, name: &str) -> f32 {
        match effect.uniforms.iter().find(|(n, _)| *n == name).unwrap().1 {
            Uniform::Float(v) => v,
            Uniform::Vec2(v) => v[0],
            Uniform::Vec4(v) => v[0],
        }
    }

    #[test]
    fn lines_reach_every_corner() {
        let all = lines([500.0, 350.0], PLATE, 12.0);
        assert_eq!(all.len(), 12);
        // Верхняя сторона: от оси в обе стороны, за углы.
        assert!(
            all.iter()
                .any(|l| l.a == [500.0, 50.0] && l.b == [88.0, 50.0])
        );
        assert!(
            all.iter()
                .any(|l| l.a == [500.0, 50.0] && l.b == [912.0, 50.0])
        );
        assert!(all.iter().all(|l| l.from < l.to && l.to <= 1.0));
        // Из угла — без линий нулевой длины.
        let corner = lines([100.0, 50.0], PLATE, 0.0);
        assert!(corner.len() < 12 && corner.iter().all(|l| l.a != l.b));
    }

    #[test]
    fn window_follows_lines_and_they_vanish() {
        let pen = pen();
        let at = |t| frame(t, [500.0, 350.0], PLATE, &pen);
        let start = at(0.0);
        assert!(!start.content && start.area == Rect::default());
        let middle = at(200.0);
        assert!(middle.content && number(&middle, "lines") > 0.0);
        assert!(number(&middle, "front") < 1.0, "дальние углы ещё закрыты");
        assert!(at(420.0).area.contains(PLATE.loc()));
        let end = at(pen.length());
        assert_eq!(number(&end, "lines"), 0.0);
        assert!(
            number(&end, "front") >= 1.0 + pen.soft - 1e-4,
            "открыто всё"
        );
        // Набор чисел один и тот же: шейдер собран под него.
        let names = |e: &Effect| e.uniforms.iter().map(|(n, _)| *n).collect::<Vec<_>>();
        assert_eq!(names(&start), names(&end));
    }

    #[test]
    fn steps_can_be_instant() {
        let pen = Pen {
            lines: 0.0,
            erase: 0.0,
            ..pen()
        };
        let effect = frame(100.0, [500.0, 350.0], PLATE, &pen);
        assert_eq!(number(&effect, "lines"), 0.0);
        assert!(effect.content);
    }
}
