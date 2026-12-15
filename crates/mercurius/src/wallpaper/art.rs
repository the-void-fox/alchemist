//! Процедурные обои: круг трансмутации тонкими линиями цвета чернил на
//! бумаге — кольца с делениями, вписанные многоугольники и звёзды, знаки
//! планет и стихий по кольцу, «планеты» на орбитах. Рисунок задаёт число
//! (`seed`): одно число — один рисунок, на любом мониторе одинаковый.
//! Кольца медленно вращаются, если анимация включена.
//!
//! Или картинка PNG — вписанная, обрезанная или растянутая, по желанию
//! серая и притемнённая.

use std::{any::Any, f64::consts::TAU, sync::Arc, time::Duration};

use accesskit::{Node, Role};
use mercurius::{
    paint::Painter,
    text::TextStyle,
    theme::Rgba,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
};
use parley::Layout;
use serde::Deserialize;
use vello_cpu::{
    Pixmap,
    kurbo::{BezPath, Circle, Point, Rect, Shape, Stroke},
};

/// Как картинка ложится на экран.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Fit {
    /// Заполнить экран, обрезав лишнее.
    #[default]
    Cover,
    /// Целиком, с полями цвета бумаги.
    Contain,
    /// Растянуть, не глядя на пропорции.
    Stretch,
}

/// Знаки для кольца: наборы, из которых рисунок берёт один.
const SETS: &[&[&str]] = &[
    // Семь планет — семь металлов.
    &["☉", "☽", "☿", "♀", "♂", "♃", "♄"],
    // Четыре стихии.
    &["🜁", "🜂", "🜃", "🜄"],
    // Tria prima: сера, ртуть, соль.
    &["🜍", "☿", "🜔"],
    // Двенадцать знаков зодиака.
    &[
        "♈", "♉", "♊", "♋", "♌", "♍", "♎", "♏", "♐", "♑", "♒", "♓",
    ],
    // Операции Великого делания.
    &["🜍", "🜔", "🜂", "🜄", "🜁", "🜃", "🝆", "🜚"],
];

/// Девизы для подписи в углу.
const MOTTOS: &[&str] = &[
    "solve et coagula",
    "visita interiora terrae",
    "obscurum per obscurius",
    "igne natura renovatur integra",
    "ars totum requirit hominem",
    "as above, so below",
];

/// Простой генератор: из одного числа — всегда одна и та же череда.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// 0..1.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.unit()
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[(self.next() % items.len() as u64) as usize]
    }
    fn chance(&mut self, p: f64) -> bool {
        self.unit() < p
    }
}

#[derive(Clone, Debug)]
struct Ring {
    /// Доля радиуса всего круга.
    r: f64,
    alpha: f64,
    width: f64,
    dash: Option<[f64; 2]>,
    ticks: usize,
    /// Оборотов в минуту, со знаком.
    speed: f64,
    phase: f64,
}

#[derive(Clone, Debug)]
struct Polygon {
    n: usize,
    /// Шаг по вершинам: 1 — многоугольник, больше — звезда.
    step: usize,
    r: f64,
    alpha: f64,
    phase: f64,
    speed: f64,
}

#[derive(Clone, Debug)]
struct Orbit {
    r: f64,
    phase: f64,
    speed: f64,
    size: f64,
}

#[derive(Clone, Debug)]
struct Plan {
    rings: Vec<Ring>,
    polygons: Vec<Polygon>,
    spokes: usize,
    spoke_phase: f64,
    orbits: Vec<Orbit>,
    glyph_r: f64,
    glyph_speed: f64,
    glyphs: &'static [&'static str],
    motto: &'static str,
}

impl Plan {
    fn new(seed: u64) -> Self {
        let mut rng = Rng(seed ^ 0xA1C4_E415_7000_0001);
        let count = 4 + (rng.next() % 4) as usize;
        let mut radii: Vec<f64> = (0..count).map(|_| rng.range(0.18, 1.0)).collect();
        radii.push(1.0);
        radii.sort_by(f64::total_cmp);
        radii.dedup_by(|a, b| (*a - *b).abs() < 0.04);
        let rings = radii
            .iter()
            .map(|&r| Ring {
                r,
                alpha: rng.range(0.10, 0.24),
                width: if rng.chance(0.2) { 1.5 } else { 1.0 },
                dash: rng
                    .chance(0.25)
                    .then(|| [rng.range(2.0, 6.0), rng.range(4.0, 10.0)]),
                ticks: if rng.chance(0.45) {
                    *rng.pick(&[12, 24, 36, 60, 72, 90])
                } else {
                    0
                },
                speed: rng.range(-0.12, 0.12),
                phase: rng.unit() * TAU,
            })
            .collect();
        let shapes = [
            (3, 1),
            (4, 1),
            (5, 2),
            (6, 1),
            (6, 2),
            (7, 2),
            (7, 3),
            (8, 3),
            (9, 4),
        ];
        let polygons = (0..1 + rng.next() % 3)
            .map(|_| {
                let &(n, step) = rng.pick(&shapes);
                Polygon {
                    n,
                    step,
                    r: *rng.pick(&radii[..radii.len().saturating_sub(1).max(1)]),
                    alpha: rng.range(0.08, 0.18),
                    phase: rng.unit() * TAU,
                    speed: rng.range(-0.05, 0.05),
                }
            })
            .collect();
        let orbits = (0..2 + rng.next() % 3)
            .map(|_| Orbit {
                r: *rng.pick(&radii),
                phase: rng.unit() * TAU,
                speed: rng.range(0.15, 0.6) * if rng.chance(0.5) { 1.0 } else { -1.0 },
                size: rng.range(2.0, 4.5),
            })
            .collect();
        Self {
            rings,
            polygons,
            spokes: *rng.pick(&[0, 0, 4, 6, 8, 12]),
            spoke_phase: rng.unit() * TAU,
            orbits,
            glyph_r: rng.range(0.55, 0.85),
            glyph_speed: rng.range(-0.04, 0.04),
            glyphs: rng.pick(SETS),
            motto: rng.pick(MOTTOS),
        }
    }
}

#[derive(Clone)]
pub enum Kind {
    Art {
        seed: u64,
        /// Где центр круга по ширине экрана: 0 — левый край, 1 — правый.
        position: f64,
        /// Размер круга: доля меньшей стороны экрана.
        size: f64,
        caption: bool,
        /// Дата римскими цифрами — для подписи.
        date: String,
    },
    Image {
        pixmap: Arc<Pixmap>,
        fit: Fit,
        /// Насколько притемнить: 0 — как есть.
        dim: f64,
    },
}

pub struct Art {
    id: String,
    kind: Kind,
    plan: Option<Plan>,
    glyphs: Vec<Layout<Rgba>>,
    center: Option<Layout<Rgba>>,
    caption: Option<Layout<Rgba>>,
    /// Время, от которого считать повороты (анимация выключена — стоит).
    pub clock: Option<Duration>,
}

impl Art {
    pub fn new(id: &str, kind: Kind) -> Self {
        Self {
            id: id.into(),
            kind,
            plan: None,
            glyphs: Vec::new(),
            center: None,
            caption: None,
            clock: None,
        }
    }

    pub fn set_kind(&mut self, kind: Kind) {
        self.kind = kind;
        self.plan = None;
        self.glyphs.clear();
        self.center = None;
        self.caption = None;
    }

    fn ensure(&mut self, cx: &mut Cx) {
        let Kind::Art {
            seed,
            caption,
            ref date,
            ..
        } = self.kind
        else {
            return;
        };
        if self.plan.is_some() {
            return;
        }
        let plan = Plan::new(seed);
        let c = cx.theme.colors.clone();
        self.glyphs = plan
            .glyphs
            .iter()
            .map(|g| cx.styled(g, TextStyle::SYMBOL.scale(1.6), c.text.fade(0.42)))
            .collect();
        self.center = Some(cx.styled("☿", TextStyle::DISPLAY.scale(2.2), c.text.fade(0.30)));
        self.caption = caption.then(|| {
            cx.styled(
                &format!("{date}  —  {}", plan.motto),
                TextStyle::TAG.scale(1.1).upper(),
                c.text_faint.fade(0.8),
            )
        });
        self.plan = Some(plan);
    }

    fn paint_art(&self, cx: &Cx, painter: &mut Painter, rect: Rect, position: f64, size: f64) {
        let Some(plan) = &self.plan else { return };
        let ink = cx.theme.colors.text;
        let paper = cx.theme.colors.background;
        // Секунды для поворотов: без анимации — ноль.
        let t = self
            .clock
            .map_or(0.0, |start| cx.now.saturating_sub(start).as_secs_f64());
        let turn = |speed: f64, phase: f64| phase + t * speed * TAU / 60.0;
        let center = Point::new(
            rect.x0 + rect.width() * position.clamp(0.0, 1.0),
            rect.center().y,
        );
        let big = rect.width().min(rect.height()) * size.clamp(0.1, 1.5) / 2.0;
        let at = |r: f64, a: f64| center + (big * r * a.cos(), big * r * a.sin());

        for ring in &plan.rings {
            let r = big * ring.r;
            let mut stroke = Stroke::new(ring.width);
            if let Some(dash) = ring.dash {
                stroke = stroke.with_dashes(turn(ring.speed, ring.phase) * r, dash);
            }
            let circle = Circle::new(center, r).to_path(0.1);
            painter.stroke_path(&circle, stroke, ink.fade(ring.alpha));
            if ring.ticks > 0 {
                let a0 = turn(ring.speed, ring.phase);
                let mut path = BezPath::new();
                for k in 0..ring.ticks {
                    let a = a0 + k as f64 * TAU / ring.ticks as f64;
                    let long = k % 5 == 0;
                    let len = if long { 12.0 } else { 6.0 } / big;
                    path.move_to(at(ring.r, a));
                    path.line_to(at(ring.r - len, a));
                }
                painter.stroke_path(&path, Stroke::new(1.0), ink.fade(ring.alpha * 1.2));
            }
        }
        // Лучи от внутреннего кольца к внешнему.
        if plan.spokes > 0 {
            let inner = plan.rings.first().map_or(0.2, |r| r.r);
            let mut path = BezPath::new();
            for k in 0..plan.spokes {
                let a = plan.spoke_phase + k as f64 * TAU / plan.spokes as f64;
                path.move_to(at(inner, a));
                path.line_to(at(1.0, a));
            }
            painter.stroke_path(&path, Stroke::new(1.0), ink.fade(0.08));
        }
        for poly in &plan.polygons {
            let a0 = turn(poly.speed, poly.phase);
            let mut path = BezPath::new();
            // Звезда {n/step}: обойти вершины через `step`; если n и step не
            // взаимно просты — несколько отдельных фигур.
            let parts = gcd(poly.n, poly.step);
            let per = poly.n / parts;
            for part in 0..parts {
                for k in 0..=per {
                    let v = (part + k * poly.step) % poly.n;
                    let p = at(poly.r, a0 + v as f64 * TAU / poly.n as f64);
                    if k == 0 {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                }
                path.close_path();
            }
            painter.stroke_path(&path, Stroke::new(1.0), ink.fade(poly.alpha));
        }
        // Знаки по кольцу: кольцо под каждым разорвано бумагой.
        let ga = turn(plan.glyph_speed, 0.0);
        let gr = big * plan.glyph_r;
        painter.stroke_path(
            &Circle::new(center, gr).to_path(0.1),
            Stroke::new(1.0),
            ink.fade(0.16),
        );
        for (i, layout) in self.glyphs.iter().enumerate() {
            let a = ga - TAU / 4.0 + i as f64 * TAU / self.glyphs.len() as f64;
            let p = center + (gr * a.cos(), gr * a.sin());
            let (w, h) = (f64::from(layout.width()), f64::from(layout.height()));
            let hole = w.max(h) * 0.75;
            painter.fill(
                Rect::from_center_size(p, (hole * 2.0, hole * 2.0)),
                hole,
                paper,
            );
            painter.stroke(
                Rect::from_center_size(p, (hole * 2.0, hole * 2.0)),
                hole,
                1.0,
                ink.fade(0.14),
            );
            painter.text(layout, p.x - w / 2.0, p.y - h / 2.0);
        }
        // Планеты на орбитах.
        for orbit in &plan.orbits {
            let p = at(orbit.r, turn(orbit.speed, orbit.phase));
            let s = orbit.size;
            painter.fill(
                Rect::from_center_size(p, (s * 2.0, s * 2.0)),
                s,
                ink.fade(0.55),
            );
        }
        if let Some(c) = &self.center {
            let (w, h) = (f64::from(c.width()), f64::from(c.height()));
            painter.text(c, center.x - w / 2.0, center.y - h / 2.0);
        }
        if let Some(caption) = &self.caption {
            let h = f64::from(caption.height());
            painter.text(caption, rect.x0 + 48.0, rect.y1 - 44.0 - h);
        }
    }

    fn paint_image(
        cx: &Cx,
        painter: &mut Painter,
        rect: Rect,
        pixmap: &Arc<Pixmap>,
        fit: Fit,
        dim: f64,
    ) {
        let (w, h) = (f64::from(pixmap.width()), f64::from(pixmap.height()));
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let target = match fit {
            Fit::Stretch => rect,
            Fit::Cover | Fit::Contain => {
                let sx = rect.width() / w;
                let sy = rect.height() / h;
                let s = if fit == Fit::Cover {
                    sx.max(sy)
                } else {
                    sx.min(sy)
                };
                Rect::from_center_size(rect.center(), (w * s, h * s))
            }
        };
        painter.clipped(rect, |p| p.image(pixmap, target, 1.0));
        if dim > 0.0 {
            painter.fill(rect, 0.0, cx.theme.colors.background.fade(dim.min(1.0)));
        }
    }
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a.max(1) } else { gcd(b, a % b) }
}

impl Widget for Art {
    fn kind(&self) -> &'static str {
        "wallpaper"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn theme_changed(&mut self) {
        self.plan = None;
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (0.0, 0.0)
    }
    fn grow(&self) -> Grow {
        Grow::BOTH
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        self.ensure(cx);
        match &self.kind {
            Kind::Art { position, size, .. } => {
                self.paint_art(cx, painter, rect, *position, *size);
            }
            Kind::Image { pixmap, fit, dim } => {
                Self::paint_image(cx, painter, rect, pixmap, *fit, *dim)
            }
        }
    }
    fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
        None
    }
    fn animating(&mut self, _: Duration) -> bool {
        // Кадры ведёт таймер обоев (несколько в секунду), а не монитор.
        false
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Image);
        node.set_label("Обои");
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Сегодняшняя дата римскими цифрами: «XV · XII · MMXXVI».
pub fn roman_date(day: u32, month: u32, year: i32) -> String {
    format!(
        "{} · {} · {}",
        roman(day as usize),
        roman(month as usize),
        roman(year.max(1) as usize)
    )
}

fn roman(mut n: usize) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_picture() {
        let a = Plan::new(42);
        let b = Plan::new(42);
        let c = Plan::new(43);
        assert_eq!(format!("{a:?}"), format!("{b:?}"));
        assert_ne!(format!("{a:?}"), format!("{c:?}"));
        // Внешнее кольцо есть всегда, кольца по возрастанию.
        assert_eq!(a.rings.last().map(|r| r.r), Some(1.0));
        assert!(a.rings.windows(2).all(|w| w[0].r < w[1].r));
    }

    #[test]
    fn stars_and_dates() {
        assert_eq!(gcd(6, 2), 2);
        assert_eq!(gcd(7, 3), 1);
        assert_eq!(roman_date(15, 12, 2026), "XV · XII · MMXXVI");
    }
}
