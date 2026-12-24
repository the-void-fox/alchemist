//! Процедурные обои: тонкие линии цвета чернил на бумаге. Четыре рисунка
//! (первый, «большой знак», — в sign.rs):
//! круг трансмутации (кольца с делениями, звёзды, знаки по кольцу),
//! планеты на орбитах вокруг Солнца с поясом зодиака и «квадратура круга».
//! Рисунок задаёт число (`seed`): одно число — один рисунок. Знаки ставятся
//! по центру их контура, а размеры считаются от радиуса круга. Движется всё
//! очень медленно — см. [`Art::motion`].

use std::{any::Any, f64::consts::TAU, sync::Arc, time::Duration};

use accesskit::{Node, Role};
use mercurius::{
    paint::Painter,
    text::{TextStyle, glyph_outlines, ink_bounds},
    theme::Rgba,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
};
use parley::Layout;
use serde::Deserialize;

use crate::sign::{self, Look, Parts, SignArt, SignChoice, SignKind};
use vello_cpu::{
    Pixmap,
    kurbo::{Affine, BezPath, Circle, Point, Rect, Shape, Stroke},
};

/// Какой рисунок.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Style {
    /// По числу-зерну: каждый день и на каждом мониторе — свой.
    #[default]
    Auto,
    /// Круг трансмутации: кольца с делениями, звёзды, знаки по кольцу.
    Circle,
    /// Планеты на орбитах вокруг Солнца, по краю — зодиак.
    Orrery,
    /// «Квадратура круга»: круг, треугольник, круг, квадрат, круг.
    Emblem,
    /// Большой знак (сера, ртуть или соль) в круге со шкалами, девизом и
    /// построением. Только по просьбе: `auto` его не выбирает.
    Sign,
}

impl Style {
    fn pick(self, rng: &mut Rng) -> Self {
        match self {
            Self::Auto => *rng.pick(&[Self::Circle, Self::Circle, Self::Orrery, Self::Emblem]),
            other => other,
        }
    }
}

/// Знаки для кольца круга трансмутации: рисунок берёт один набор.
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

/// Знак в середине круга.
const CENTERS: &[&str] = &["☿", "☉", "🜍", "🜔", "🜂", "🜚"];

const ZODIAC: [&str; 12] = [
    "♈", "♉", "♊", "♋", "♌", "♍", "♎", "♏", "♐", "♑", "♒", "♓",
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
    fn sign(&mut self) -> f64 {
        if self.chance(0.5) { 1.0 } else { -1.0 }
    }
}

/// Скорости — в оборотах в минуту. Они малы нарочно: на 1080p край круга
/// проходит 1–3 пикселя в секунду. Так движение видно, если вглядеться, и
/// не отвлекает; а кадров нужно немного (см. [`Art::motion`]).
const RPM: f64 = TAU / 60.0;

#[derive(Clone, Debug)]
struct Ring {
    /// Доля радиуса всего круга.
    r: f64,
    alpha: f64,
    width: f64,
    dash: Option<[f64; 2]>,
    ticks: usize,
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
struct CirclePlan {
    rings: Vec<Ring>,
    polygons: Vec<Polygon>,
    spokes: usize,
    spoke_phase: f64,
    orbits: Vec<Orbit>,
    glyph_r: f64,
    glyph_speed: f64,
    glyphs: &'static [&'static str],
    center: &'static str,
}

impl CirclePlan {
    fn new(rng: &mut Rng) -> Self {
        let count = 4 + (rng.next() % 4) as usize;
        let mut radii: Vec<f64> = (0..count).map(|_| rng.range(0.2, 1.0)).collect();
        radii.push(1.0);
        radii.sort_by(f64::total_cmp);
        radii.dedup_by(|a, b| (*a - *b).abs() < 0.05);
        let rings: Vec<Ring> = radii
            .iter()
            .map(|&r| Ring {
                r,
                alpha: rng.range(0.12, 0.26),
                width: if rng.chance(0.2) { 1.5 } else { 1.0 },
                dash: rng
                    .chance(0.25)
                    .then(|| [rng.range(2.0, 6.0), rng.range(4.0, 10.0)]),
                ticks: if rng.chance(0.45) {
                    *rng.pick(&[12, 24, 36, 60, 72, 90])
                } else {
                    0
                },
                speed: rng.range(-0.04, 0.04),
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
                    r: *rng.pick(&radii[1.min(radii.len() - 1)..]),
                    alpha: rng.range(0.10, 0.2),
                    phase: rng.unit() * TAU,
                    speed: rng.range(-0.025, 0.025),
                }
            })
            .collect();
        let orbits = (0..2 + rng.next() % 3)
            .map(|_| Orbit {
                r: *rng.pick(&radii),
                phase: rng.unit() * TAU,
                speed: rng.range(0.015, 0.045) * rng.sign(),
                size: rng.range(2.0, 4.0),
            })
            .collect();
        Self {
            rings,
            polygons,
            spokes: *rng.pick(&[0, 0, 4, 6, 8, 12]),
            spoke_phase: rng.unit() * TAU,
            orbits,
            glyph_r: rng.range(0.55, 0.85),
            glyph_speed: rng.range(-0.015, 0.015),
            glyphs: *rng.pick(SETS),
            center: *rng.pick(CENTERS),
        }
    }

    /// Радиус самого внутреннего кольца — рамка для знака в середине.
    fn inner(&self) -> f64 {
        self.rings.first().map_or(0.25, |r| r.r)
    }

    /// Быстрее всего, в долях радиуса в секунду.
    fn speed(&self) -> f64 {
        let rings = self.rings.iter().map(|r| r.speed.abs() * r.r);
        let polys = self.polygons.iter().map(|p| p.speed.abs() * p.r);
        let orbits = self.orbits.iter().map(|o| o.speed.abs() * o.r);
        rings
            .chain(polys)
            .chain(orbits)
            .chain([self.glyph_speed.abs() * self.glyph_r])
            .fold(0.0, f64::max)
            * RPM
    }
}

#[derive(Clone, Debug)]
struct Planet {
    glyph: &'static str,
    r: f64,
    phase: f64,
    speed: f64,
}

#[derive(Clone, Debug)]
struct OrreryPlan {
    planets: Vec<Planet>,
    /// Луна у третьей планеты: фаза и скорость.
    moon: (f64, f64),
    zodiac_phase: f64,
    zodiac_speed: f64,
    dashed: Vec<bool>,
}

impl OrreryPlan {
    fn new(rng: &mut Rng) -> Self {
        let names = ["☿", "♀", "♁", "♂", "♃", "♄"];
        let base = [0.25, 0.35, 0.46, 0.58, 0.70, 0.82];
        // Внешняя — медленнее всех; внутренние быстрее, как у Кеплера:
        // скорость обратна радиусу в степени полтора.
        let outer = rng.range(0.004, 0.007);
        let planets = names
            .iter()
            .zip(base)
            .map(|(&glyph, r)| {
                let r = r + rng.range(-0.015, 0.015);
                Planet {
                    glyph,
                    r,
                    phase: rng.unit() * TAU,
                    speed: -outer * (r / 0.82).powf(-1.5),
                }
            })
            .collect();
        Self {
            planets,
            moon: (rng.unit() * TAU, -0.12),
            zodiac_phase: rng.unit() * TAU,
            zodiac_speed: rng.range(0.002, 0.004) * rng.sign(),
            dashed: (0..6).map(|_| rng.chance(0.3)).collect(),
        }
    }

    fn speed(&self) -> f64 {
        let planets = self.planets.iter().map(|p| p.speed.abs() * p.r);
        planets
            .chain([self.zodiac_speed.abs(), self.moon.1.abs() * 0.05])
            .fold(0.0, f64::max)
            * RPM
    }
}

#[derive(Clone, Debug)]
struct EmblemPlan {
    triangle_phase: f64,
    triangle_speed: f64,
    square_phase: f64,
    square_speed: f64,
    ticks: usize,
    center: &'static str,
}

impl EmblemPlan {
    fn new(rng: &mut Rng) -> Self {
        let speed = rng.range(0.008, 0.016);
        Self {
            triangle_phase: rng.unit() * TAU,
            triangle_speed: speed * rng.sign(),
            square_phase: rng.unit() * TAU,
            square_speed: -speed * rng.range(1.2, 1.8),
            ticks: *rng.pick(&[72, 120, 144]),
            center: *rng.pick(CENTERS),
        }
    }

    fn speed(&self) -> f64 {
        (self.triangle_speed.abs() * 0.92).max(self.square_speed.abs() * 0.46) * RPM
    }
}

/// Большой знак: какой и как быстро вращаются шкалы.
#[derive(Clone, Debug)]
struct SignPlan {
    kind: SignKind,
    /// Число для подписи «круг № …».
    number: u64,
}

impl SignPlan {
    fn speed(&self) -> f64 {
        // Шкалы лежат на радиусе 500 из 575.
        sign::SMALL_SPEED.abs().max(sign::LARGE_SPEED.abs()) * (500.0 / 575.0) * RPM
    }
}

#[derive(Clone, Debug)]
enum Plan {
    Sign(SignPlan),
    Circle(CirclePlan),
    Orrery(OrreryPlan),
    Emblem(EmblemPlan),
}

#[derive(Clone, Debug)]
struct Drawing {
    plan: Plan,
    motto: &'static str,
}

impl Drawing {
    fn new(seed: u64, style: Style, sign: SignChoice) -> Self {
        let mut rng = Rng(seed ^ 0xA1C4_E415_7000_0001);
        let plan = match style.pick(&mut rng) {
            Style::Sign => Plan::Sign(SignPlan {
                kind: sign.resolve(seed / 7),
                number: seed,
            }),
            Style::Orrery => Plan::Orrery(OrreryPlan::new(&mut rng)),
            Style::Emblem => Plan::Emblem(EmblemPlan::new(&mut rng)),
            Style::Circle | Style::Auto => Plan::Circle(CirclePlan::new(&mut rng)),
        };
        Self {
            plan,
            motto: *rng.pick(MOTTOS),
        }
    }

    /// Быстрее всего движется точка рисунка — доля радиуса в секунду.
    fn speed(&self) -> f64 {
        match &self.plan {
            Plan::Sign(p) => p.speed(),
            Plan::Circle(p) => p.speed(),
            Plan::Orrery(p) => p.speed(),
            Plan::Emblem(p) => p.speed(),
        }
    }
}

/// Что нарисовать.
#[derive(Clone)]
pub struct Sketch {
    pub seed: u64,
    pub style: Style,
    /// Где центр круга по ширине экрана: 0 — левый край, 1 — правый.
    pub position: f64,
    /// Размер круга: доля меньшей стороны экрана.
    pub size: f64,
    pub caption: bool,
    /// Какой знак у вида `sign` и какие части рисуются.
    pub sign: SignChoice,
    pub parts: SignParts,
    /// Где они стоят и что в них написано.
    pub look: Look,
    /// Дата римскими цифрами — для подписи.
    pub date: String,
}

/// Какие части рисунка включены (ключи `[art]`): зерно — у всех видов,
/// остальное — у `sign`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignParts {
    pub motto: bool,
    pub construction: bool,
    pub grain: bool,
    pub margin_note: bool,
}

/// Знак, свёрстанный нужного размера, и где у него краска: ставится по
/// центру контура, а не рамки строки.
struct Mark {
    layout: Layout<Rgba>,
    ink: Rect,
}

impl Mark {
    /// Знак с краской высотой около `height` пикселей.
    fn new(cx: &mut Cx, text: &str, height: f64, color: Rgba) -> Self {
        let base = f64::from(cx.theme.font.size).max(1.0);
        let probe = 100.0;
        let style = |px: f64| TextStyle::SYMBOL.scale((px / base) as f32);
        let layout = cx.styled(text, style(probe), color);
        let ink_height = ink_bounds(&layout).map_or(probe * 0.7, |r| r.height().max(1.0));
        let layout = cx.styled(text, style(probe * height / ink_height), color);
        let ink = ink_bounds(&layout).unwrap_or_else(|| {
            Rect::new(
                0.0,
                0.0,
                f64::from(layout.width()),
                f64::from(layout.height()),
            )
        });
        Self { layout, ink }
    }

    /// Нарисовать так, чтобы середина краски пришлась на `p`.
    fn draw(&self, painter: &mut Painter, p: Point) {
        let c = self.ink.center();
        painter.text(&self.layout, p.x - c.x, p.y - c.y);
    }

    /// Обвести контур тонкой линией (большой знак в середине: залитый, он
    /// спорит с волосяными линиями круга) и чуть тронуть заливкой.
    fn engrave(&self, painter: &mut Painter, p: Point, ink: Rgba) {
        let c = self.ink.center();
        let path = Affine::translate((p.x - c.x, p.y - c.y)) * glyph_outlines(&self.layout);
        painter.fill_path(&path, ink.fade(0.05));
        painter.stroke_path(&path, thin(1.0), ink.fade(0.5));
    }

    /// Радиус круга, в который знак помещается.
    fn radius(&self) -> f64 {
        self.ink.width().hypot(self.ink.height()) / 2.0
    }
}

/// Знаки рисунка, свёрстанные под нынешний радиус.
#[derive(Default)]
struct Marks {
    big: f64,
    center: Option<Mark>,
    ring: Vec<Mark>,
    small: Vec<Mark>,
    caption: Option<Layout<Rgba>>,
}

pub struct Art {
    id: String,
    sketch: Sketch,
    drawing: Option<Drawing>,
    marks: Marks,
    /// Вид `sign`: неподвижное, свёрстанное один раз на размер.
    sign: Option<SignArt>,
    /// Плитка зерна бумаги для прочих видов и чьими чернилами она.
    grain: Option<(Rgba, Arc<Pixmap>)>,
    /// Время, от которого считать повороты (анимация выключена — стоит).
    pub clock: Option<Duration>,
    /// Последний нарисованный круг и скорость его самой быстрой точки.
    motion: Option<(Rect, f64)>,
    /// Где движутся части вида `sign`: их можно рисовать отдельно.
    moving: Vec<Rect>,
}

/// Перо для обводки — тонкое, на целые пиксели не смотрим.
fn thin(width: f64) -> Stroke {
    Stroke::new(width)
}

/// Бумажный круг под знаком и тонкая обводка: линии под знаком прерваны.
fn hole(painter: &mut Painter, p: Point, r: f64, paper: Rgba, line: Rgba) {
    let rect = Rect::from_center_size(p, (r * 2.0, r * 2.0));
    painter.fill(rect, r, paper);
    painter.stroke(rect, r, 1.0, line);
}

impl Art {
    pub fn new(id: &str, sketch: Sketch) -> Self {
        Self {
            id: id.into(),
            sketch,
            drawing: None,
            marks: Marks::default(),
            sign: None,
            grain: None,
            clock: None,
            motion: None,
            moving: Vec::new(),
        }
    }

    pub fn set_sketch(&mut self, sketch: Sketch) {
        self.sketch = sketch;
        self.drawing = None;
        self.marks = Marks::default();
        self.sign = None;
        self.grain = None;
        self.motion = None;
        self.moving.clear();
    }

    /// Где рисунок движется (логические точки поверхности) и сколько
    /// пикселей в секунду проходит самая быстрая его точка: по этому обои
    /// перерисовывают только круг и выбирают, сколько кадров нужно, чтобы
    /// за кадр ничто не сдвигалось больше чем на долю пикселя. `None` —
    /// ещё не рисовался или неподвижен.
    pub fn motion(&self) -> Option<(Rect, f64)> {
        self.clock.and(self.motion)
    }

    fn ensure(&mut self, cx: &mut Cx, big: f64) {
        let Sketch {
            seed,
            style,
            caption,
            sign,
            ref date,
            ..
        } = self.sketch;
        let drawing = self
            .drawing
            .get_or_insert_with(|| Drawing::new(seed, style, sign));
        if (self.marks.big - big).abs() < 0.5 {
            return;
        }
        let c = cx.theme.colors.clone();
        let mut marks = Marks {
            big,
            ..Marks::default()
        };
        match &drawing.plan {
            // У вида `sign` своя вёрстка: см. paint_sign.
            Plan::Sign(_) => {}
            Plan::Circle(p) => {
                let inner = p.inner() * big;
                let height = (inner * 1.05).clamp(big * 0.16, big * 0.34);
                marks.center = Some(Mark::new(cx, p.center, height, c.text.fade(0.34)));
                marks.ring = p
                    .glyphs
                    .iter()
                    .map(|g| Mark::new(cx, g, big * 0.052, c.text.fade(0.46)))
                    .collect();
            }
            Plan::Orrery(p) => {
                marks.center = Some(Mark::new(cx, "☉", big * 0.16, c.text.fade(0.42)));
                marks.ring = p
                    .planets
                    .iter()
                    .map(|pl| Mark::new(cx, pl.glyph, big * 0.04, c.text.fade(0.5)))
                    .collect();
                marks.small = ZODIAC
                    .iter()
                    .map(|g| Mark::new(cx, g, big * 0.034, c.text.fade(0.4)))
                    .collect();
                marks
                    .small
                    .push(Mark::new(cx, "☽", big * 0.022, c.text.fade(0.45)));
            }
            Plan::Emblem(p) => {
                marks.center = Some(Mark::new(cx, p.center, big * 0.3, c.text.fade(0.34)));
                // Вершины треугольника — tria prima, квадрата — стихии.
                marks.ring = ["🜍", "☿", "🜔"]
                    .iter()
                    .map(|g| Mark::new(cx, g, big * 0.05, c.text.fade(0.46)))
                    .collect();
                marks.small = ["🜁", "🜂", "🜃", "🜄"]
                    .iter()
                    .map(|g| Mark::new(cx, g, big * 0.04, c.text.fade(0.42)))
                    .collect();
            }
        }
        marks.caption = caption.then(|| {
            cx.styled(
                &format!("{date}  —  {}", drawing.motto),
                TextStyle::TAG.scale(1.1).upper(),
                c.text_faint.fade(0.8),
            )
        });
        self.marks = marks;
    }

    fn paint_art(
        &mut self,
        cx: &mut Cx,
        painter: &mut Painter,
        rect: Rect,
        position: f64,
        size: f64,
    ) {
        let center = Point::new(
            rect.x0 + rect.width() * position.clamp(0.0, 1.0),
            rect.center().y,
        );
        let big = (rect.width().min(rect.height()) * size.clamp(0.1, 1.5) / 2.0).round();
        self.ensure(cx, big);
        if matches!(self.drawing.as_ref().map(|d| &d.plan), Some(Plan::Sign(_))) {
            return self.paint_sign(cx, painter, rect, center, big);
        }
        // Зерно бумаги — под рисунком любого вида, как у `sign`.
        if self.sketch.parts.grain {
            let ink = cx.theme.colors.text;
            if self.grain.as_ref().is_none_or(|(had, _)| *had != ink) {
                self.grain = Some((
                    ink,
                    Arc::new(sign::grain_tile(ink, &self.sketch.look.grain)),
                ));
            }
            if let Some((_, tile)) = &self.grain {
                sign::paint_grain(painter, tile, rect);
            }
        }
        let Some(drawing) = &self.drawing else { return };
        // Секунды для поворотов: без анимации — ноль.
        let t = self
            .clock
            .map_or(0.0, |start| cx.now.saturating_sub(start).as_secs_f64());
        let s = Scene {
            center,
            big,
            t,
            ink: cx.theme.colors.text,
            paper: cx.theme.colors.background,
        };
        match &drawing.plan {
            Plan::Sign(_) => {}
            Plan::Circle(p) => s.circle(painter, p, &self.marks),
            Plan::Orrery(p) => s.orrery(painter, p, &self.marks),
            Plan::Emblem(p) => s.emblem(painter, p, &self.marks),
        }
        // Круг с запасом на знаки у края и толщину линий.
        let reach = big * 1.02 + 16.0;
        let disc = Rect::from_center_size(center, (reach * 2.0, reach * 2.0)).intersect(rect);
        self.motion = Some((disc, drawing.speed() * big));
        if let Some(caption) = &self.marks.caption {
            let h = f64::from(caption.height());
            painter.text(caption, rect.x0 + 48.0, rect.y1 - 44.0 - h);
        }
    }

    fn paint_sign(
        &mut self,
        cx: &mut Cx,
        painter: &mut Painter,
        rect: Rect,
        center: Point,
        big: f64,
    ) {
        let Some(drawing) = &self.drawing else {
            return;
        };
        let Sketch {
            caption,
            parts,
            look,
            ..
        } = &self.sketch;
        let Plan::Sign(plan) = &drawing.plan else {
            return;
        };
        let key = (big, rect.width(), rect.height());
        if self.sign.as_ref().map(SignArt::key) != Some(key) {
            let parts = Parts {
                sign: true,
                motto: parts.motto,
                construction: parts.construction,
                axes: parts.construction,
                grain: parts.grain,
                margin_note: parts.margin_note,
                caption: *caption,
            };
            self.sign = Some(SignArt::new(
                cx,
                plan.kind,
                plan.number,
                big,
                (rect.width(), rect.height()),
                parts,
                look,
            ));
        }
        let t = self
            .clock
            .map_or(0.0, |start| cx.now.saturating_sub(start).as_secs_f64());
        if let Some(art) = &self.sign {
            art.paint(painter, &cx.theme.colors, rect, center, t);
            self.moving = (art.moving(center).into_iter())
                .map(|r| r.intersect(rect))
                .filter(|r| r.area() > 0.0)
                .collect();
        }
        let reach = big * 1.02 + 16.0;
        let disc = Rect::from_center_size(center, (reach * 2.0, reach * 2.0)).intersect(rect);
        self.motion = Some((disc, drawing.speed() * big));
    }
}

/// Всё, что нужно рисунку в этом кадре.
struct Scene {
    center: Point,
    big: f64,
    /// Секунды от начала.
    t: f64,
    ink: Rgba,
    paper: Rgba,
}

impl Scene {
    fn turn(&self, speed: f64, phase: f64) -> f64 {
        phase + self.t * speed * RPM
    }

    fn at(&self, r: f64, a: f64) -> Point {
        self.center + (self.big * r * a.cos(), self.big * r * a.sin())
    }

    fn ring(&self, painter: &mut Painter, r: f64, width: f64, alpha: f64) {
        painter.stroke_path(
            &Circle::new(self.center, self.big * r).to_path(0.1),
            thin(width),
            self.ink.fade(alpha),
        );
    }

    /// Деления по кольцу `r` внутрь: каждое `long`-е — длиннее.
    fn ticks(&self, painter: &mut Painter, r: f64, n: usize, a0: f64, long: usize, alpha: f64) {
        let mut path = BezPath::new();
        for k in 0..n {
            let a = a0 + k as f64 * TAU / n as f64;
            let len = if long > 0 && k % long == 0 { 12.0 } else { 6.0 } / self.big;
            path.move_to(self.at(r, a));
            path.line_to(self.at(r - len, a));
        }
        painter.stroke_path(&path, thin(1.0), self.ink.fade(alpha));
    }

    /// Многоугольник или звезда {n/step}, вписанные в кольцо `r`.
    fn star(&self, painter: &mut Painter, n: usize, step: usize, r: f64, a0: f64, alpha: f64) {
        let mut path = BezPath::new();
        // Если n и step не взаимно просты — несколько отдельных фигур.
        let parts = gcd(n, step);
        let per = n / parts;
        for part in 0..parts {
            for k in 0..=per {
                let v = (part + k * step) % n;
                let p = self.at(r, a0 + v as f64 * TAU / n as f64);
                if k == 0 {
                    path.move_to(p);
                } else {
                    path.line_to(p);
                }
            }
            path.close_path();
        }
        painter.stroke_path(&path, thin(1.0), self.ink.fade(alpha));
    }

    /// Знак в бумажном круге на кольце.
    fn marked(&self, painter: &mut Painter, mark: &Mark, p: Point, alpha: f64) {
        hole(
            painter,
            p,
            mark.radius() + 7.0,
            self.paper,
            self.ink.fade(alpha),
        );
        mark.draw(painter, p);
    }

    fn circle(&self, painter: &mut Painter, plan: &CirclePlan, marks: &Marks) {
        for ring in &plan.rings {
            let r = self.big * ring.r;
            let mut stroke = thin(ring.width);
            if let Some(dash) = ring.dash {
                stroke = stroke.with_dashes(self.turn(ring.speed, ring.phase) * r, dash);
            }
            painter.stroke_path(
                &Circle::new(self.center, r).to_path(0.1),
                stroke,
                self.ink.fade(ring.alpha),
            );
            if ring.ticks > 0 {
                let a0 = self.turn(ring.speed, ring.phase);
                self.ticks(painter, ring.r, ring.ticks, a0, 5, ring.alpha * 1.2);
            }
        }
        // Лучи от внутреннего кольца к внешнему.
        if plan.spokes > 0 {
            let mut path = BezPath::new();
            for k in 0..plan.spokes {
                let a = plan.spoke_phase + k as f64 * TAU / plan.spokes as f64;
                path.move_to(self.at(plan.inner(), a));
                path.line_to(self.at(1.0, a));
            }
            painter.stroke_path(&path, thin(1.0), self.ink.fade(0.08));
        }
        for poly in &plan.polygons {
            let a0 = self.turn(poly.speed, poly.phase);
            self.star(painter, poly.n, poly.step, poly.r, a0, poly.alpha);
        }
        // Знаки по кольцу.
        self.ring(painter, plan.glyph_r, 1.0, 0.16);
        let ga = self.turn(plan.glyph_speed, 0.0);
        for (i, mark) in marks.ring.iter().enumerate() {
            let a = ga - TAU / 4.0 + i as f64 * TAU / marks.ring.len() as f64;
            self.marked(painter, mark, self.at(plan.glyph_r, a), 0.14);
        }
        // Планеты на орбитах.
        for orbit in &plan.orbits {
            let p = self.at(orbit.r, self.turn(orbit.speed, orbit.phase));
            let s = orbit.size;
            painter.fill(
                Rect::from_center_size(p, (s * 2.0, s * 2.0)),
                s,
                self.ink.fade(0.55),
            );
        }
        if let Some(mark) = &marks.center {
            mark.engrave(painter, self.center, self.ink);
        }
    }

    fn orrery(&self, painter: &mut Painter, plan: &OrreryPlan, marks: &Marks) {
        // Пояс зодиака: два кольца, двенадцать домов, знаки в поясе.
        let (outer, inner) = (1.0, 0.91);
        self.ring(painter, outer, 1.0, 0.22);
        self.ring(painter, inner, 1.0, 0.18);
        let za = self.turn(plan.zodiac_speed, plan.zodiac_phase);
        self.ticks(painter, outer, 72, za, 6, 0.2);
        let mut houses = BezPath::new();
        for k in 0..12 {
            let a = za + k as f64 * TAU / 12.0;
            houses.move_to(self.at(inner, a));
            houses.line_to(self.at(outer - 12.0 / self.big, a));
        }
        painter.stroke_path(&houses, thin(1.0), self.ink.fade(0.16));
        for (k, mark) in marks.small.iter().take(12).enumerate() {
            let a = za + (k as f64 + 0.5) * TAU / 12.0;
            mark.draw(painter, self.at((outer + inner) / 2.0 - 3.0 / self.big, a));
        }
        // Солнце и его лучи.
        let mut rays = BezPath::new();
        for k in 0..16 {
            let a = k as f64 * TAU / 16.0;
            let long = if k % 2 == 0 { 0.19 } else { 0.165 };
            rays.move_to(self.at(0.125, a));
            rays.line_to(self.at(long, a));
        }
        painter.stroke_path(&rays, thin(1.0), self.ink.fade(0.2));
        if let Some(mark) = &marks.center {
            mark.draw(painter, self.center);
        }
        // Орбиты и планеты.
        for (i, planet) in plan.planets.iter().enumerate() {
            let r = self.big * planet.r;
            let mut stroke = thin(1.0);
            if plan.dashed.get(i).copied().unwrap_or(false) {
                stroke = stroke.with_dashes(0.0, [2.0, 5.0]);
            }
            painter.stroke_path(
                &Circle::new(self.center, r).to_path(0.1),
                stroke,
                self.ink.fade(0.15),
            );
        }
        for (i, planet) in plan.planets.iter().enumerate() {
            let a = self.turn(planet.speed, planet.phase);
            let p = self.at(planet.r, a);
            if let Some(mark) = marks.ring.get(i) {
                self.marked(painter, mark, p, 0.2);
                // Луна — у Земли.
                if planet.glyph == "♁"
                    && let Some(moon) = marks.small.get(12)
                {
                    let orbit = mark.radius() + 7.0 + moon.radius() + 6.0;
                    let m = self.turn(plan.moon.1, plan.moon.0);
                    painter.stroke_path(
                        &Circle::new(p, orbit).to_path(0.1),
                        thin(1.0).with_dashes(0.0, [1.5, 3.5]),
                        self.ink.fade(0.18),
                    );
                    let mp = p + (orbit * m.cos(), orbit * m.sin());
                    hole(
                        painter,
                        mp,
                        moon.radius() + 3.0,
                        self.paper,
                        self.ink.fade(0.0),
                    );
                    moon.draw(painter, mp);
                }
            }
        }
    }

    fn emblem(&self, painter: &mut Painter, plan: &EmblemPlan, marks: &Marks) {
        // Внешний круг с делениями и второй — чуть внутри.
        self.ring(painter, 1.0, 1.0, 0.24);
        self.ring(painter, 0.965, 1.0, 0.14);
        self.ticks(painter, 1.0, plan.ticks, 0.0, 6, 0.2);
        // Построение: диаметры пунктиром.
        let mut axes = BezPath::new();
        for a in [0.0, TAU / 4.0] {
            axes.move_to(self.at(0.965, a));
            axes.line_to(self.at(0.965, a + TAU / 2.0));
        }
        painter.stroke_path(
            &axes,
            thin(1.0).with_dashes(0.0, [3.0, 6.0]),
            self.ink.fade(0.08),
        );
        // Треугольник в круге, круг в треугольнике (вдвое меньше), квадрат
        // в нём и круг в квадрате.
        let ta = self.turn(plan.triangle_speed, plan.triangle_phase);
        let tri = 0.9;
        self.star(painter, 3, 1, tri, ta, 0.24);
        self.ring(painter, tri / 2.0, 1.0, 0.2);
        let sa = self.turn(plan.square_speed, plan.square_phase);
        self.star(painter, 4, 1, tri / 2.0, sa, 0.22);
        self.ring(painter, tri / 2.0 / 2f64.sqrt(), 1.0, 0.16);
        if let Some(mark) = &marks.center {
            mark.engrave(painter, self.center, self.ink);
        }
        for (k, mark) in marks.ring.iter().enumerate() {
            let a = ta + k as f64 * TAU / 3.0;
            self.marked(painter, mark, self.at(tri, a), 0.18);
        }
        for (k, mark) in marks.small.iter().enumerate() {
            let a = sa + k as f64 * TAU / 4.0;
            self.marked(painter, mark, self.at(tri / 2.0, a), 0.16);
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
        self.marks = Marks::default();
        self.sign = None;
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (0.0, 0.0)
    }
    fn grow(&self) -> Grow {
        Grow::BOTH
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let (position, size) = (self.sketch.position, self.sketch.size);
        self.paint_art(cx, painter, rect, position, size);
    }
    fn moving(&self) -> Option<&[Rect]> {
        (self.clock.is_some() && !self.moving.is_empty()).then_some(&self.moving)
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
        // Кадры ведёт таймер обоев, а не монитор.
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
        let a = Drawing::new(42, Style::Circle, SignChoice::Sulfur);
        let b = Drawing::new(42, Style::Circle, SignChoice::Sulfur);
        let c = Drawing::new(43, Style::Circle, SignChoice::Sulfur);
        assert_eq!(format!("{a:?}"), format!("{b:?}"));
        assert_ne!(format!("{a:?}"), format!("{c:?}"));
        // Внешнее кольцо есть всегда, кольца по возрастанию.
        let Plan::Circle(p) = &a.plan else { panic!() };
        assert_eq!(p.rings.last().map(|r| r.r), Some(1.0));
        assert!(p.rings.windows(2).all(|w| w[0].r < w[1].r));
    }

    #[test]
    fn every_style_is_slow() {
        // На 1080p радиус круга ~465 px: край — не быстрее 4 px/с.
        let mut styles = std::collections::HashSet::new();
        for seed in 0..200 {
            let d = Drawing::new(seed, Style::Auto, SignChoice::Sulfur);
            styles.insert(std::mem::discriminant(&d.plan));
            let px = d.speed() * 465.0;
            assert!(px > 0.0 && px < 4.0, "seed {seed}: {px} px/с");
        }
        assert_eq!(styles.len(), 3, "auto выбирает все три рисунка");
    }

    /// Сколько стоит кадр: `cargo test --release -p mercurius frame_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn frame_cost() {
        let all = SignParts {
            motto: true,
            construction: true,
            grain: true,
            margin_note: true,
        };
        eprintln!("— circle");
        frame_cost_of(Style::Circle, all);
        for (name, parts) in [
            ("sign, всё", all),
            (
                "sign без зерна",
                SignParts {
                    grain: false,
                    ..all
                },
            ),
            (
                "sign без девиза",
                SignParts {
                    motto: false,
                    ..all
                },
            ),
            (
                "sign без обоих",
                SignParts {
                    grain: false,
                    motto: false,
                    ..all
                },
            ),
        ] {
            eprintln!("— {name}");
            frame_cost_of(Style::Sign, parts);
        }
    }

    fn frame_cost_of(style: Style, parts: SignParts) {
        use mercurius::{layout::Group, paint::Painter, theme::Theme, ui::Ui};
        let sketch = Sketch {
            seed: 7,
            style,
            position: 0.62,
            size: 0.86,
            caption: true,
            sign: SignChoice::Sulfur,
            parts,
            look: Look::default(),
            date: "XV · XII · MMXXVI".into(),
        };
        let mut ui = Ui::new(Theme::default(), "bench").root(Group::column().padding(0.0).gap(0.0));
        let mut art = Art::new("art", sketch);
        art.clock = Some(Duration::ZERO);
        ui.push(art);
        let (w, h) = (1920u16, 1080u16);
        ui.resize(f64::from(w), f64::from(h));
        let mut painter = Painter::new();
        let mut buf = vec![0u8; usize::from(w) * usize::from(h) * 4];
        let n = 40;
        let start = std::time::Instant::now();
        for i in 0..n {
            painter.begin(w, h, 1.0);
            ui.paint(&mut painter, Duration::from_millis(i * 33));
            painter.finish(&mut buf);
        }
        let per = start.elapsed() / n as u32;
        eprintln!("кадр 1920×1080: {per:?}");
        // Только круг: так рисует обои Shell::redraw_region.
        let (disc, speed) = {
            let art = ui.get_mut::<Art>("art").unwrap();
            art.motion().unwrap()
        };
        let (rw, rh) = (disc.width().ceil() as u16, disc.height().ceil() as u16);
        let mut region = vec![0u8; usize::from(rw) * usize::from(rh) * 4];
        let start = std::time::Instant::now();
        for i in 0..n {
            painter.begin_region(rw, rh, 1.0, (disc.x0, disc.y0));
            ui.paint(&mut painter, Duration::from_millis(i * 33));
            painter.finish(&mut region);
            let last = buf.clone();
            buf.copy_from_slice(&last);
        }
        let per = start.elapsed() / n as u32;
        eprintln!("круг {rw}×{rh} + копия кадра: {per:?}; край — {speed:.2} px/с");
        // Только движущееся: так рисует Shell::draw_moving.
        if ui.moving().is_empty() {
            return;
        }
        let start = std::time::Instant::now();
        for i in 0..n {
            painter.begin_region(rw, rh, 1.0, (disc.x0, disc.y0));
            ui.paint_moving(&mut painter, Duration::from_millis(i * 33));
            painter.finish_over(&mut region);
        }
        eprintln!("только движущееся: {:?}", start.elapsed() / n as u32);
    }

    /// Неподвижное и движущееся по отдельности дают тот же кадр, а за
    /// своими местами движущееся не бывает.
    #[test]
    fn moving_parts_over_still_ones_are_the_same_picture() {
        use mercurius::{
            layout::Group,
            paint::{Painter, Pass},
            theme::Theme,
            ui::Ui,
        };
        let sketch = Sketch {
            seed: 7,
            style: Style::Sign,
            position: 0.62,
            size: 0.8,
            caption: true,
            sign: SignChoice::Sulfur,
            parts: SignParts {
                motto: true,
                construction: true,
                grain: true,
                margin_note: true,
            },
            look: Look::default(),
            date: "XV · XII · MMXXVI".into(),
        };
        let mut ui = Ui::new(Theme::default(), "test").root(Group::column().padding(0.0).gap(0.0));
        let mut art = Art::new("art", sketch);
        art.clock = Some(Duration::ZERO);
        ui.push(art);
        let (w, h) = (960u16, 540u16);
        ui.resize(f64::from(w), f64::from(h));
        let mut painter = Painter::new();
        let size = usize::from(w) * usize::from(h) * 4;
        let mut still = vec![0u8; size];
        painter.begin(w, h, 1.0);
        painter.only(Pass::Still);
        ui.paint(&mut painter, Duration::ZERO);
        painter.finish(&mut still);
        let places = ui.moving();
        assert!(!places.is_empty());
        for at in [0, 7, 100, 1234].map(Duration::from_secs) {
            let mut whole = vec![0u8; size];
            painter.begin(w, h, 1.0);
            ui.paint(&mut painter, at);
            painter.finish(&mut whole);
            let mut split = still.clone();
            painter.begin(w, h, 1.0);
            ui.paint_moving(&mut painter, at);
            painter.finish_over(&mut split);
            for (i, (a, b)) in whole.iter().zip(&split).enumerate() {
                assert!(a.abs_diff(*b) <= 2, "{at:?}: точка {i}: {a} и {b}");
            }
            for (i, (a, b)) in split.iter().zip(&still).enumerate() {
                let p = (
                    (i / 4 % usize::from(w)) as f64,
                    (i / 4 / usize::from(w)) as f64,
                );
                let inside = |r: &Rect| {
                    p.0 >= r.x0.floor()
                        && p.0 < r.x1.ceil()
                        && p.1 >= r.y0.floor()
                        && p.1 < r.y1.ceil()
                };
                assert!(
                    a == b || places.iter().any(inside),
                    "{at:?}: {p:?} вне мест"
                );
            }
        }
    }

    #[test]
    fn stars_and_dates() {
        assert_eq!(gcd(6, 2), 2);
        assert_eq!(gcd(7, 3), 1);
        assert_eq!(roman_date(15, 12, 2026), "XV · XII · MMXXVI");
    }
}
