//! Процедурные обои: тонкие линии цвета чернил на бумаге. Три рисунка:
//! круг трансмутации (кольца с делениями, звёзды, знаки по кольцу),
//! планеты на орбитах вокруг Солнца с поясом зодиака и «квадратура круга».
//! Рисунок задаёт число (`seed`): одно число — один рисунок. Знаки ставятся
//! по центру их контура, а размеры считаются от радиуса круга. Движется всё
//! очень медленно — см. [`Art::motion`].
//!
//! Или картинка PNG — вписанная, обрезанная или растянутая, по желанию
//! серая и притемнённая.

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
use vello_cpu::{
    Pixmap,
    kurbo::{Affine, BezPath, Circle, Point, Rect, Shape, Stroke},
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
            glyphs: rng.pick(SETS),
            center: rng.pick(CENTERS),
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
            center: rng.pick(CENTERS),
        }
    }

    fn speed(&self) -> f64 {
        (self.triangle_speed.abs() * 0.92).max(self.square_speed.abs() * 0.46) * RPM
    }
}

#[derive(Clone, Debug)]
enum Plan {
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
    fn new(seed: u64, style: Style) -> Self {
        let mut rng = Rng(seed ^ 0xA1C4_E415_7000_0001);
        let plan = match style.pick(&mut rng) {
            Style::Orrery => Plan::Orrery(OrreryPlan::new(&mut rng)),
            Style::Emblem => Plan::Emblem(EmblemPlan::new(&mut rng)),
            Style::Circle | Style::Auto => Plan::Circle(CirclePlan::new(&mut rng)),
        };
        Self {
            plan,
            motto: rng.pick(MOTTOS),
        }
    }

    /// Быстрее всего движется точка рисунка — доля радиуса в секунду.
    fn speed(&self) -> f64 {
        match &self.plan {
            Plan::Circle(p) => p.speed(),
            Plan::Orrery(p) => p.speed(),
            Plan::Emblem(p) => p.speed(),
        }
    }
}

#[derive(Clone)]
pub enum Kind {
    Art {
        seed: u64,
        style: Style,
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

/// Слои лежат в порядке рисования: непрозрачные подложки знаков должны
/// закрывать линии под ними, но не линии, нарисованные следом.
#[derive(Default)]
struct RasterLayers {
    scale: f64,
    items: Vec<Raster>,
    cursor: usize,
    #[cfg(test)]
    direct: bool,
}

struct Raster {
    image: Arc<Pixmap>,
    rect: Rect,
    mask: BezPath,
}

impl Raster {
    /// Не берём пробы из прозрачной середины колец и между лучами.
    /// Запас в один тексель сохраняет край при билинейной фильтрации.
    fn mask(image: &Pixmap, scale: f64, extent: f64) -> BezPath {
        let w = usize::from(image.width());
        let h = usize::from(image.height());
        let pixels = image.data_as_u8_slice();
        let block = (16.0 * scale).ceil() as usize;
        let coord = |p: usize| p as f64 / scale - extent;
        let mut mask = BezPath::new();
        for y in (0..h).step_by(block) {
            let bottom = (y + block).min(h);
            let mut start = None;
            for x in (0..w).step_by(block).chain(std::iter::once(w)) {
                let visible = x < w
                    && (y.saturating_sub(1)..(bottom + 1).min(h)).any(|row| {
                        let left = x.saturating_sub(1);
                        let right = (x + block + 1).min(w);
                        pixels[(row * w + left) * 4..(row * w + right) * 4]
                            .chunks_exact(4)
                            .any(|px| px[3] != 0)
                    });
                if visible {
                    start.get_or_insert(x);
                } else if let Some(left) = start.take() {
                    mask.extend(
                        Rect::new(coord(left), coord(y), coord(x), coord(bottom))
                            .path_elements(0.1),
                    );
                }
            }
        }
        mask
    }
}

impl RasterLayers {
    fn begin(&mut self, scale: f64) {
        if self.scale != scale {
            self.items.clear();
            self.scale = scale;
        }
        self.cursor = 0;
    }

    fn paint(
        &mut self,
        painter: &mut Painter,
        position: Point,
        angle: f64,
        radius: f64,
        draw: impl FnOnce(&mut Painter),
    ) {
        let transform = Affine::translate(position.to_vec2()) * Affine::rotate(angle);
        #[cfg(test)]
        if self.direct {
            painter.transformed(transform, draw);
            return;
        }
        if self.cursor == self.items.len() {
            // Двойное разрешение сохраняет тонкие линии при повороте.
            let scale = (self.scale * 2.0).min(2048.0 / radius);
            let half = (radius * scale).ceil();
            let size = (half * 2.0) as u16;
            let extent = half / scale;
            let mut image = Pixmap::new(size, size);
            let mut raster = Painter::new();
            raster.begin_region(size, size, scale, (-half, -half));
            draw(&mut raster);
            raster.finish(image.data_as_u8_slice_mut());
            self.items.push(Raster {
                mask: Raster::mask(&image, scale, extent),
                image: Arc::new(image),
                rect: Rect::new(-extent, -extent, extent, extent),
            });
        }
        let layer = &self.items[self.cursor];
        self.cursor += 1;
        painter.transformed(transform, |p| {
            p.image_masked(&layer.image, layer.rect, 1.0, Some(&layer.mask));
        });
    }
}

pub struct Art {
    id: String,
    kind: Kind,
    drawing: Option<Drawing>,
    marks: Marks,
    layers: RasterLayers,
    /// Время, от которого считать повороты (анимация выключена — стоит).
    pub clock: Option<Duration>,
    /// Последний нарисованный круг и скорость его самой быстрой точки.
    motion: Option<(Rect, f64)>,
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
    pub fn new(id: &str, kind: Kind) -> Self {
        Self {
            id: id.into(),
            kind,
            drawing: None,
            marks: Marks::default(),
            layers: RasterLayers::default(),
            clock: None,
            motion: None,
        }
    }

    pub fn is_art(&self) -> bool {
        matches!(self.kind, Kind::Art { .. })
    }

    pub fn set_kind(&mut self, kind: Kind) {
        self.kind = kind;
        self.drawing = None;
        self.marks = Marks::default();
        self.layers.items.clear();
        self.motion = None;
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
        let Kind::Art {
            seed,
            style,
            caption,
            ref date,
            ..
        } = self.kind
        else {
            return;
        };
        let drawing = self
            .drawing
            .get_or_insert_with(|| Drawing::new(seed, style));
        if (self.marks.big - big).abs() < 0.5 {
            return;
        }
        let c = cx.theme.colors.clone();
        let mut marks = Marks {
            big,
            ..Marks::default()
        };
        match &drawing.plan {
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
        self.layers.items.clear();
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
        if big < 1.0 {
            self.motion = None;
            return;
        }
        self.ensure(cx, big);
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
        self.layers.begin(painter.scale());
        match &drawing.plan {
            Plan::Circle(p) => s.circle(painter, &mut self.layers, p, &self.marks),
            Plan::Orrery(p) => s.orrery(painter, &mut self.layers, p, &self.marks),
            Plan::Emblem(p) => s.emblem(painter, &mut self.layers, p, &self.marks),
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

/// Всё, что нужно рисунку в этом кадре.
#[derive(Clone, Copy)]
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

    fn circle(
        &self,
        painter: &mut Painter,
        layers: &mut RasterLayers,
        plan: &CirclePlan,
        marks: &Marks,
    ) {
        let local = self.local();
        for ring in &plan.rings {
            let r = self.big * ring.r;
            let a = self.turn(ring.speed, ring.phase);
            // Положительное смещение штриха укорачивает первый штрих.
            layers.paint(
                painter,
                self.center,
                if ring.dash.is_some() { -a } else { 0.0 },
                r + 2.0,
                |p| {
                    let mut stroke = thin(ring.width);
                    if let Some(dash) = ring.dash {
                        stroke = stroke.with_dashes(0.0, dash);
                    }
                    p.stroke_path(
                        &Circle::new(Point::ORIGIN, r).to_path(0.1),
                        stroke,
                        self.ink.fade(ring.alpha),
                    );
                },
            );
            if ring.ticks > 0 {
                layers.paint(painter, self.center, a, r + 2.0, |p| {
                    local.ticks(p, ring.r, ring.ticks, 0.0, 5, ring.alpha * 1.2);
                });
            }
        }
        if plan.spokes > 0 {
            layers.paint(painter, self.center, 0.0, self.big + 2.0, |p| {
                let mut path = BezPath::new();
                for k in 0..plan.spokes {
                    let a = plan.spoke_phase + k as f64 * TAU / plan.spokes as f64;
                    path.move_to(local.at(plan.inner(), a));
                    path.line_to(local.at(1.0, a));
                }
                p.stroke_path(&path, thin(1.0), self.ink.fade(0.08));
            });
        }
        for poly in &plan.polygons {
            let a = self.turn(poly.speed, poly.phase);
            layers.paint(painter, self.center, a, self.big * poly.r + 2.0, |p| {
                local.star(p, poly.n, poly.step, poly.r, 0.0, poly.alpha);
            });
        }
        layers.paint(
            painter,
            self.center,
            0.0,
            self.big * plan.glyph_r + 2.0,
            |p| {
                local.ring(p, plan.glyph_r, 1.0, 0.16);
            },
        );
        let ga = self.turn(plan.glyph_speed, 0.0);
        for (i, mark) in marks.ring.iter().enumerate() {
            let a = ga - TAU / 4.0 + i as f64 * TAU / marks.ring.len() as f64;
            self.mark_layer(painter, layers, mark, self.at(plan.glyph_r, a), 0.14);
        }
        for orbit in &plan.orbits {
            let center = self.at(orbit.r, self.turn(orbit.speed, orbit.phase));
            let r = orbit.size;
            layers.paint(painter, center, 0.0, r + 2.0, |p| {
                p.fill(
                    Rect::from_center_size(Point::ORIGIN, (r * 2.0, r * 2.0)),
                    r,
                    self.ink.fade(0.55),
                );
            });
        }
        if let Some(mark) = &marks.center {
            layers.paint(painter, self.center, 0.0, mark.radius() + 2.0, |p| {
                mark.engrave(p, Point::ORIGIN, self.ink);
            });
        }
    }

    fn orrery(
        &self,
        painter: &mut Painter,
        layers: &mut RasterLayers,
        plan: &OrreryPlan,
        marks: &Marks,
    ) {
        let local = self.local();
        let (outer, inner) = (1.0, 0.91);
        layers.paint(painter, self.center, 0.0, self.big + 2.0, |p| {
            local.ring(p, outer, 1.0, 0.22);
            local.ring(p, inner, 1.0, 0.18);
        });
        let za = self.turn(plan.zodiac_speed, plan.zodiac_phase);
        layers.paint(painter, self.center, za, self.big + 2.0, |p| {
            local.ticks(p, outer, 72, 0.0, 6, 0.2);
            let mut houses = BezPath::new();
            for k in 0..12 {
                let a = k as f64 * TAU / 12.0;
                houses.move_to(local.at(inner, a));
                houses.line_to(local.at(outer - 12.0 / self.big, a));
            }
            p.stroke_path(&houses, thin(1.0), self.ink.fade(0.16));
        });
        for (k, mark) in marks.small.iter().take(12).enumerate() {
            let a = za + (k as f64 + 0.5) * TAU / 12.0;
            let center = self.at((outer + inner) / 2.0 - 3.0 / self.big, a);
            layers.paint(painter, center, 0.0, mark.radius() + 2.0, |p| {
                mark.draw(p, Point::ORIGIN);
            });
        }
        // Солнце и орбиты неподвижны и лежат в одном слое.
        layers.paint(painter, self.center, 0.0, self.big + 2.0, |p| {
            let mut rays = BezPath::new();
            for k in 0..16 {
                let a = k as f64 * TAU / 16.0;
                let long = if k % 2 == 0 { 0.19 } else { 0.165 };
                rays.move_to(local.at(0.125, a));
                rays.line_to(local.at(long, a));
            }
            p.stroke_path(&rays, thin(1.0), self.ink.fade(0.2));
            if let Some(mark) = &marks.center {
                mark.draw(p, Point::ORIGIN);
            }
            for (i, planet) in plan.planets.iter().enumerate() {
                let r = self.big * planet.r;
                let mut stroke = thin(1.0);
                if plan.dashed.get(i).copied().unwrap_or(false) {
                    stroke = stroke.with_dashes(0.0, [2.0, 5.0]);
                }
                p.stroke_path(
                    &Circle::new(Point::ORIGIN, r).to_path(0.1),
                    stroke,
                    self.ink.fade(0.15),
                );
            }
        });
        for (i, planet) in plan.planets.iter().enumerate() {
            let center = self.at(planet.r, self.turn(planet.speed, planet.phase));
            if let Some(mark) = marks.ring.get(i) {
                self.mark_layer(painter, layers, mark, center, 0.2);
                if planet.glyph == "♁"
                    && let Some(moon) = marks.small.get(12)
                {
                    let orbit = mark.radius() + 7.0 + moon.radius() + 6.0;
                    layers.paint(painter, center, 0.0, orbit + 2.0, |p| {
                        p.stroke_path(
                            &Circle::new(Point::ORIGIN, orbit).to_path(0.1),
                            thin(1.0).with_dashes(0.0, [1.5, 3.5]),
                            self.ink.fade(0.18),
                        );
                    });
                    let m = self.turn(plan.moon.1, plan.moon.0);
                    let mp = center + (orbit * m.cos(), orbit * m.sin());
                    layers.paint(painter, mp, 0.0, moon.radius() + 5.0, |p| {
                        hole(
                            p,
                            Point::ORIGIN,
                            moon.radius() + 3.0,
                            self.paper,
                            self.ink.fade(0.0),
                        );
                        moon.draw(p, Point::ORIGIN);
                    });
                }
            }
        }
    }

    fn emblem(
        &self,
        painter: &mut Painter,
        layers: &mut RasterLayers,
        plan: &EmblemPlan,
        marks: &Marks,
    ) {
        let local = self.local();
        layers.paint(painter, self.center, 0.0, self.big + 2.0, |p| {
            local.ring(p, 1.0, 1.0, 0.24);
            local.ring(p, 0.965, 1.0, 0.14);
            local.ticks(p, 1.0, plan.ticks, 0.0, 6, 0.2);
            let mut axes = BezPath::new();
            for a in [0.0, TAU / 4.0] {
                axes.move_to(local.at(0.965, a));
                axes.line_to(local.at(0.965, a + TAU / 2.0));
            }
            p.stroke_path(
                &axes,
                thin(1.0).with_dashes(0.0, [3.0, 6.0]),
                self.ink.fade(0.08),
            );
        });
        let ta = self.turn(plan.triangle_speed, plan.triangle_phase);
        let sa = self.turn(plan.square_speed, plan.square_phase);
        let tri = 0.9;
        let square = tri / 2.0;
        layers.paint(painter, self.center, ta, self.big * tri + 2.0, |p| {
            local.star(p, 3, 1, tri, 0.0, 0.24);
        });
        layers.paint(painter, self.center, 0.0, self.big * square + 2.0, |p| {
            local.ring(p, square, 1.0, 0.2);
        });
        layers.paint(painter, self.center, sa, self.big * square + 2.0, |p| {
            local.star(p, 4, 1, square, 0.0, 0.22);
        });
        layers.paint(
            painter,
            self.center,
            0.0,
            self.big * square / 2f64.sqrt() + 2.0,
            |p| {
                local.ring(p, square / 2f64.sqrt(), 1.0, 0.16);
                if let Some(mark) = &marks.center {
                    mark.engrave(p, Point::ORIGIN, self.ink);
                }
            },
        );
        for (k, mark) in marks.ring.iter().enumerate() {
            let a = ta + k as f64 * TAU / 3.0;
            self.mark_layer(painter, layers, mark, self.at(tri, a), 0.18);
        }
        for (k, mark) in marks.small.iter().enumerate() {
            let a = sa + k as f64 * TAU / 4.0;
            self.mark_layer(painter, layers, mark, self.at(square, a), 0.16);
        }
    }

    fn local(&self) -> Self {
        Self {
            center: Point::ORIGIN,
            ..*self
        }
    }

    fn mark_layer(
        &self,
        painter: &mut Painter,
        layers: &mut RasterLayers,
        mark: &Mark,
        center: Point,
        alpha: f64,
    ) {
        layers.paint(painter, center, 0.0, mark.radius() + 9.0, |p| {
            self.marked(p, mark, Point::ORIGIN, alpha);
        });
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
        self.layers.items.clear();
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (0.0, 0.0)
    }
    fn grow(&self) -> Grow {
        Grow::BOTH
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        match &self.kind {
            Kind::Art { position, size, .. } => {
                let (position, size) = (*position, *size);
                self.paint_art(cx, painter, rect, position, size);
            }
            Kind::Image { pixmap, fit, dim } => {
                Self::paint_image(cx, painter, rect, pixmap, *fit, *dim)
            }
        }
    }
    fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
        None
    }
    fn tracks_motion(&self) -> bool {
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
        let a = Drawing::new(42, Style::Circle);
        let b = Drawing::new(42, Style::Circle);
        let c = Drawing::new(43, Style::Circle);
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
            let d = Drawing::new(seed, Style::Auto);
            styles.insert(std::mem::discriminant(&d.plan));
            let px = d.speed() * 465.0;
            assert!(px > 0.0 && px < 4.0, "seed {seed}: {px} px/с");
        }
        assert_eq!(styles.len(), 3, "auto выбирает все три рисунка");
    }

    #[test]
    fn raster_layers_reuse_geometry_until_scale_changes() {
        let mut layers = RasterLayers::default();
        let mut painter = Painter::new();
        painter.begin(32, 32, 1.0);
        let mut builds = 0;
        for (scale, angle) in [(1.0, 0.0), (1.0, 0.1), (2.0, 0.2)] {
            layers.begin(scale);
            layers.paint(&mut painter, Point::new(16.0, 16.0), angle, 8.0, |p| {
                builds += 1;
                p.fill(Rect::new(-5.0, -1.0, 5.0, 1.0), 0.0, Rgba([255; 4]));
            });
        }
        assert_eq!(builds, 2);
        assert_eq!(layers.items.len(), 1);
        assert!(!layers.items[0].mask.elements().is_empty());
    }

    /// Сколько стоит кадр: `cargo test --release -p mercurius frame_cost -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn frame_cost() {
        for (w, h) in [(1920u16, 1080u16), (2560, 1440)] {
            for direct in [true, false] {
                frame_cost_at(w, h, direct);
            }
        }
    }

    fn frame_cost_at(w: u16, h: u16, direct: bool) {
        use mercurius::{layout::Group, paint::Painter, theme::Theme, ui::Ui};
        let mode = if direct {
            "геометрия"
        } else {
            "слои"
        };
        let kind = Kind::Art {
            seed: 7,
            style: Style::Circle,
            position: 0.62,
            size: 0.86,
            caption: true,
            date: "XV · XII · MMXXVI".into(),
        };
        let mut ui = Ui::new(Theme::default(), "bench").root(Group::column().padding(0.0).gap(0.0));
        let mut art = Art::new("art", kind);
        art.clock = Some(Duration::ZERO);
        art.layers.direct = direct;
        ui.push(art);
        ui.resize(f64::from(w), f64::from(h));
        let mut painter = Painter::new();
        let mut buf = vec![0u8; usize::from(w) * usize::from(h) * 4];
        let n = 40;
        let cold = std::time::Instant::now();
        painter.begin(w, h, 1.0);
        ui.paint(&mut painter, Duration::ZERO);
        painter.finish(&mut buf);
        eprintln!("{mode}, первый кадр {w}×{h}: {:?}", cold.elapsed());
        let start = std::time::Instant::now();
        for i in 0..n {
            painter.begin(w, h, 1.0);
            ui.paint(&mut painter, Duration::from_millis(i * 33));
            painter.finish(&mut buf);
        }
        let per = start.elapsed() / n as u32;
        eprintln!("{mode}, кадр {w}×{h}: {per:?}");
        // Только круг: так рисует обои Shell::redraw_region.
        let (disc, speed) = {
            let art = ui.get_mut::<Art>("art").unwrap();
            art.motion().unwrap()
        };
        let (rw, rh) = (disc.width().ceil() as u16, disc.height().ceil() as u16);
        let mut region = vec![0u8; usize::from(rw) * usize::from(rh) * 4];
        let mut canvas = vec![0; buf.len()];
        let start = std::time::Instant::now();
        for i in 0..n {
            painter.begin_region(rw, rh, 1.0, (disc.x0, disc.y0));
            ui.paint(&mut painter, Duration::from_millis(i * 33));
            painter.finish(&mut region);
            canvas.copy_from_slice(&buf);
            std::hint::black_box(&canvas);
        }
        let per = start.elapsed() / n as u32;
        eprintln!("{mode}, круг {rw}×{rh} + копия кадра: {per:?}; край — {speed:.2} px/с");
    }

    #[test]
    fn stars_and_dates() {
        assert_eq!(gcd(6, 2), 2);
        assert_eq!(gcd(7, 3), 1);
        assert_eq!(roman_date(15, 12, 2026), "XV · XII · MMXXVI");
    }
}
