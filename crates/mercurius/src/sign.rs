// Обоям не нужны планеты, блокировке — сера и рисунок с подписью.
#![cfg_attr(
    not(all(feature = "wallpaper-art", feature = "lock")),
    allow(dead_code)
)]

//! Круг «большого знака» — общий у обоев (`style = "sign"`) и экрана
//! блокировки: один знак толстым штрихом в середине круга (у обоев —
//! сера, ртуть или соль, у блокировки — планета дня), вокруг — построение,
//! шкалы с делениями, девиз дугой, знаки стихий, подпись и метка стадии на
//! полях. Рисунок по макету 2560×1440; размеры в коде «макетные» и
//! масштабируются от радиуса пояса девиза.
//!
//! Неподвижное (знак, построение, девиз, зерно, подписи) считается один
//! раз на размер экрана и лежит готовыми путями и вёрстками; каждый кадр
//! пересчитываются только деления шкал — они медленно вращаются (у обоев)
//! или поворачиваются на деление с каждым знаком пароля (у блокировки).

use std::{f64::consts::TAU, sync::Arc};

use mercurius::{
    paint::Painter,
    text::{TextStyle, glyph_outlines, ink_bounds},
    theme::{Colors, Rgba, Stage},
    widget::Cx,
};
use parley::Layout;
use serde::Deserialize;
use vello_cpu::{
    Pixmap,
    kurbo::{Affine, Arc as Sweep, BezPath, Cap, Circle, Join, Point, Rect, Shape, Stroke, Vec2},
};

/// Радиус пояса девиза в макете: от него считается масштаб.
pub const BELT: f64 = 575.0;
/// Круги макета: внешний, внутренний, шкала, ряд знаков стихий.
const OUTER: f64 = 540.0;
const INNER: f64 = 440.0;
const SCALE: f64 = 500.0;
const ELEMENTS: f64 = 465.0;
/// Радиус, по которому стоят буквы девиза, и где девиз начинается (угол
/// от востока по часовой стрелке).
const MOTTO_R: f64 = 554.0;
const MOTTO_START: f64 = 0.6215 * TAU;
const MOTTO: &str = "VISITA · INTERIORA · TERRAE · RECTIFICANDO · INVENIES · OCCULTUM · LAPIDEM";
/// Зерно: сторона плитки, доля закрашенных точек и сколько в точке
/// чернил. Как в макете: каждая пятая точка листа светлее на 4 уровня из
/// 255, в среднем лист не светлеет заметно.
const GRAIN_TILE: u16 = 256;
const GRAIN_DENSITY: f64 = 0.2;
const GRAIN_INK: f64 = 0.019;
/// Скорости шкал, обороты в минуту (мелкая и крупная — в разные стороны).
pub const SMALL_SPEED: f64 = 0.03;
pub const LARGE_SPEED: f64 = -0.02;

/// Какой знак просит конфиг.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SignChoice {
    /// По числу-зерну: каждый день и на каждом мониторе — свой.
    Auto,
    /// Сера 🜍.
    #[default]
    Sulfur,
    /// Ртуть ☿.
    Mercury,
    /// Соль 🜔.
    Salt,
}

/// Какой знак нарисован: вещество (обои) или планета (день недели на
/// экране блокировки; у ртути и Меркурия знак один).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SignKind {
    Sulfur,
    Mercury,
    Salt,
    Moon,
    Mars,
    Jupiter,
    Venus,
    Saturn,
    Sun,
}

impl SignChoice {
    pub fn resolve(self, pick: u64) -> SignKind {
        match self {
            Self::Sulfur => SignKind::Sulfur,
            Self::Mercury => SignKind::Mercury,
            Self::Salt => SignKind::Salt,
            Self::Auto => {
                [SignKind::Sulfur, SignKind::Mercury, SignKind::Salt][(pick % 3) as usize]
            }
        }
    }
}

impl SignKind {
    /// Все знаки — для проверок.
    #[cfg(test)]
    pub const ALL: [Self; 9] = [
        Self::Sulfur,
        Self::Mercury,
        Self::Salt,
        Self::Moon,
        Self::Mars,
        Self::Jupiter,
        Self::Venus,
        Self::Saturn,
        Self::Sun,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Sulfur => "Сера",
            Self::Mercury => "Ртуть",
            Self::Salt => "Соль",
            Self::Moon => "Луна",
            Self::Mars => "Марс",
            Self::Jupiter => "Юпитер",
            Self::Venus => "Венера",
            Self::Saturn => "Сатурн",
            Self::Sun => "Солнце",
        }
    }
    fn meaning(self) -> &'static str {
        match self {
            Self::Sulfur => "СЕРА — ДУША ВЕЩЕСТВА",
            Self::Mercury => "РТУТЬ — ДУХ ВЕЩЕСТВА",
            Self::Salt => "СОЛЬ — ТЕЛО ВЕЩЕСТВА",
            Self::Moon => "ЛУНА — СЕРЕБРО",
            Self::Mars => "МАРС — ЖЕЛЕЗО",
            Self::Jupiter => "ЮПИТЕР — ОЛОВО",
            Self::Venus => "ВЕНЕРА — МЕДЬ",
            Self::Saturn => "САТУРН — СВИНЕЦ",
            Self::Sun => "СОЛНЦЕ — ЗОЛОТО",
        }
    }
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Sulfur => "🜍",
            Self::Mercury => "☿",
            Self::Salt => "🜔",
            Self::Moon => "☽",
            Self::Mars => "♂",
            Self::Jupiter => "♃",
            Self::Venus => "♀",
            Self::Saturn => "♄",
            Self::Sun => "☉",
        }
    }
    fn code(self) -> &'static str {
        match self {
            Self::Sulfur => "U+1F70D",
            Self::Mercury => "U+263F",
            Self::Salt => "U+1F714",
            Self::Moon => "U+263D",
            Self::Mars => "U+2642",
            Self::Jupiter => "U+2643",
            Self::Venus => "U+2640",
            Self::Saturn => "U+2644",
            Self::Sun => "U+2609",
        }
    }
}

/// Какие части рисуются.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parts {
    /// Сам знак в середине круга (у блокировки по центру его нет: там часы
    /// и поле, а знак — маленький, над часами).
    pub sign: bool,
    pub motto: bool,
    /// Окружности и продолжения линий знака.
    pub construction: bool,
    /// Оси круга пунктиром.
    pub axes: bool,
    pub grain: bool,
    pub margin_note: bool,
    /// Подпись внизу слева.
    pub caption: bool,
}

/// Знак и его построение в макетных единицах; начало — середина круга.
#[derive(Debug)]
pub struct Geometry {
    /// Знак (осевая линия штриха), по центру контура — в начале координат.
    pub sign: BezPath,
    /// Точка, от которой строятся круги знака (у серы — центр треугольника).
    pub anchor: Point,
    /// Описанная (пунктиром) и вписанная окружности.
    pub dashed: f64,
    pub solid: f64,
    /// Горизонтали построения: высоты, где знак что-то начинает или
    /// кончает; тянутся до внутреннего круга.
    pub levels: Vec<f64>,
    /// Прямые построения, продолженные до внутреннего круга.
    pub lines: Vec<[Point; 2]>,
}

/// Сдвинуть `path` так, чтобы середина его границ пришлась на начало
/// координат; сдвиг — в ответ.
fn centered(path: BezPath) -> (BezPath, Vec2) {
    let c = path.bounding_box().center();
    let shift = Vec2::new(-c.x, -c.y);
    (Affine::translate(shift) * path, shift)
}

/// Продолжить прямую через `a` и `b` до круга радиуса `r` с центром в нуле.
fn extend(a: Point, b: Point, r: f64) -> [Point; 2] {
    let d = (b - a) / (b - a).hypot();
    // |a + t·d| = r: t² + 2(a·d)t + |a|² − r² = 0.
    let m = a.x * d.x + a.y * d.y;
    let q = a.x * a.x + a.y * a.y - r * r;
    let s = (m * m - q).max(0.0).sqrt();
    [a + d * (-m - s), a + d * (-m + s)]
}

/// Хорда круга `INNER` на высоте `y`.
fn chord(y: f64) -> [Point; 2] {
    let x = (INNER * INNER - y * y).max(0.0).sqrt();
    [Point::new(-x, y), Point::new(x, y)]
}

fn seg(path: &mut BezPath, a: Point, b: Point) {
    path.move_to(a);
    path.line_to(b);
}

pub fn geometry(kind: SignKind) -> Geometry {
    let mut sign = BezPath::new();
    let p = Point::new;
    let (dashed, solid, levels, lines, anchor);
    match kind {
        SignKind::Sulfur => {
            // Равносторонний треугольник со стороной 440, под ним стебель
            // и перекладина.
            sign.move_to(p(0.0, -254.0));
            sign.line_to(p(220.0, 127.0));
            sign.line_to(p(-220.0, 127.0));
            sign.close_path();
            seg(&mut sign, p(0.0, 127.0), p(0.0, 397.0));
            seg(&mut sign, p(-128.0, 272.0), p(128.0, 272.0));
            let (placed, shift) = centered(sign);
            sign = placed;
            let o = p(0.0, 0.0) + shift;
            let apex = o + (0.0, -254.0);
            lines = vec![
                extend(apex, o + (220.0, 127.0), INNER),
                extend(apex, o + (-220.0, 127.0), INNER),
            ];
            levels = vec![o.y + 127.0, o.y + 272.0];
            (dashed, solid, anchor) = (254.0, 127.0, o);
        }
        SignKind::Mercury => {
            // Круг, под ним крест, над ним полумесяц рогами вверх.
            sign.extend(Circle::new(p(0.0, 0.0), 115.0).to_path(0.1));
            let mut arc = BezPath::new();
            arc.move_to(p(-90.0, -205.0));
            for i in 1..=24 {
                let a = std::f64::consts::PI * f64::from(i) / 24.0;
                arc.line_to(p(-90.0 * a.cos(), -205.0 + 90.0 * a.sin()));
            }
            sign.extend(arc);
            seg(&mut sign, p(0.0, 115.0), p(0.0, 375.0));
            seg(&mut sign, p(-90.0, 245.0), p(90.0, 245.0));
            let (placed, shift) = centered(sign);
            sign = placed;
            let o = p(0.0, 0.0) + shift;
            levels = vec![o.y - 205.0, o.y + 245.0];
            lines = Vec::new();
            (dashed, solid, anchor) = (230.0, 115.0, o);
        }
        SignKind::Salt => {
            // Круг, перечёркнутый по горизонтали.
            sign.extend(Circle::new(p(0.0, 0.0), 190.0).to_path(0.1));
            seg(&mut sign, p(-190.0, 0.0), p(190.0, 0.0));
            levels = vec![-190.0, 0.0, 190.0];
            lines = Vec::new();
            (dashed, solid, anchor) = (285.0, 190.0, p(0.0, 0.0));
        }
        SignKind::Moon => {
            // Серп: дуга большого круга слева и дуга меньшего, сдвинутого
            // вправо; рога смотрят вправо.
            let (outer, inner, shift_x): (f64, f64, f64) = (200.0, 180.0, 90.0);
            // Где круги пересекаются: x² + y² = R², (x − d)² + y² = r².
            let x = (outer * outer - inner * inner + shift_x * shift_x) / (2.0 * shift_x);
            let y = (outer * outer - x * x).sqrt();
            let a0 = (-y).atan2(x);
            let a1 = y.atan2(x - shift_x);
            sign.move_to(p(x, -y));
            for i in 1..=48 {
                let a = a0 - (TAU - 2.0 * a0.abs()) * f64::from(i) / 48.0;
                sign.line_to(p(outer * a.cos(), outer * a.sin()));
            }
            for i in 1..=48 {
                let a = a1 + (TAU - 2.0 * a1) * f64::from(i) / 48.0;
                sign.line_to(p(shift_x + inner * a.cos(), inner * a.sin()));
            }
            sign.close_path();
            let (placed, shift) = centered(sign);
            sign = placed;
            let o = p(0.0, 0.0) + shift;
            levels = vec![o.y - y, o.y + y];
            lines = Vec::new();
            (dashed, solid, anchor) = (260.0, outer, o);
        }
        SignKind::Mars => {
            // Круг внизу слева, из него — стрела вверх направо, остриё —
            // уголком.
            let ring = p(-55.0, 55.0);
            let r = 143.0;
            let tip = p(195.0, -198.0);
            let d = (tip - ring) / (tip - ring).hypot();
            sign.extend(Circle::new(ring, r).to_path(0.1));
            seg(&mut sign, ring + d * r, tip);
            sign.move_to(p(75.0, -198.0));
            sign.line_to(tip);
            sign.line_to(p(195.0, -78.0));
            let (placed, shift) = centered(sign);
            sign = placed;
            let (ring, tip) = (ring + shift, tip + shift);
            lines = vec![extend(ring, tip, INNER)];
            levels = vec![tip.y];
            (dashed, solid, anchor) = (200.0, r, ring);
        }
        SignKind::Jupiter => {
            // Стойка справа, перекладина и крюк слева сверху, сходящийся
            // к началу перекладины.
            seg(&mut sign, p(100.0, -240.0), p(100.0, 240.0));
            seg(&mut sign, p(-190.0, 110.0), p(200.0, 110.0));
            sign.move_to(p(-170.0, -150.0));
            sign.curve_to(p(-170.0, -235.0), p(-30.0, -250.0), p(-30.0, -150.0));
            sign.curve_to(p(-30.0, -70.0), p(-130.0, 0.0), p(-190.0, 110.0));
            let (placed, shift) = centered(sign);
            sign = placed;
            let o = p(0.0, 0.0) + shift;
            let stem = o.x + 100.0;
            lines = vec![extend(p(stem, -1.0), p(stem, 1.0), INNER)];
            levels = vec![o.y + 110.0, o.y - 240.0];
            (dashed, solid, anchor) = (290.0, 140.0, o);
        }
        SignKind::Venus => {
            // Круг, под ним крест.
            let ring = p(0.0, -95.0);
            let r = 135.0;
            sign.extend(Circle::new(ring, r).to_path(0.1));
            seg(&mut sign, p(0.0, ring.y + r), p(0.0, 300.0));
            seg(&mut sign, p(-105.0, 190.0), p(105.0, 190.0));
            let (placed, shift) = centered(sign);
            sign = placed;
            let ring = ring + shift;
            levels = vec![shift.y + 190.0, ring.y - r];
            lines = Vec::new();
            (dashed, solid, anchor) = (2.0 * r, r, ring);
        }
        SignKind::Saturn => {
            // Стойка с перекладиной наверху, от середины стойки — дуга
            // вправо и вниз, хвост загнут.
            seg(&mut sign, p(-90.0, -260.0), p(-90.0, 230.0));
            seg(&mut sign, p(-180.0, -170.0), p(0.0, -170.0));
            sign.move_to(p(-90.0, -30.0));
            sign.curve_to(p(-40.0, -110.0), p(110.0, -120.0), p(110.0, -10.0));
            sign.curve_to(p(110.0, 70.0), p(40.0, 120.0), p(60.0, 190.0));
            sign.curve_to(p(70.0, 240.0), p(130.0, 250.0), p(160.0, 210.0));
            let (placed, shift) = centered(sign);
            sign = placed;
            let o = p(0.0, 0.0) + shift;
            let stem = o.x - 90.0;
            lines = vec![extend(p(stem, -1.0), p(stem, 1.0), INNER)];
            levels = vec![o.y - 170.0, o.y - 260.0];
            (dashed, solid, anchor) = (290.0, 140.0, o);
        }
        SignKind::Sun => {
            // Круг с точкой в середине: точка — крошечный круг, штрих
            // заливает его целиком.
            sign.extend(Circle::new(p(0.0, 0.0), 190.0).to_path(0.1));
            sign.extend(Circle::new(p(0.0, 0.0), 8.0).to_path(0.1));
            levels = vec![-190.0, 190.0];
            lines = Vec::new();
            (dashed, solid, anchor) = (285.0, 190.0, p(0.0, 0.0));
        }
    }
    Geometry {
        sign,
        anchor,
        dashed,
        solid,
        levels,
        lines,
    }
}

/// Простой генератор для зерна: одно зерно — одна плитка.
fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Плитка зерна цветом чернил: случайные точки, края стыкуются сами
/// (у каждой точки своё значение, соседей нет).
pub fn grain_tile(ink: Rgba) -> Pixmap {
    let mut tile = Pixmap::new(GRAIN_TILE, GRAIN_TILE);
    let mut state = 0x6772_6169_6E00_0001;
    for px in tile.data_as_u8_slice_mut().chunks_exact_mut(4) {
        let u = (splitmix(&mut state) >> 11) as f64 / (1u64 << 53) as f64;
        let v = (splitmix(&mut state) >> 11) as f64 / (1u64 << 53) as f64;
        if u >= GRAIN_DENSITY {
            continue;
        }
        // Сила точки чуть разная: от 0,9 до полной.
        let a = (f64::from(ink.0[3]) / 255.0) * GRAIN_INK * (0.9 + 0.1 * v);
        for (i, c) in ink.0[..3].iter().enumerate() {
            px[i] = (f64::from(*c) * a).round() as u8;
        }
        px[3] = (a * 255.0).round() as u8;
    }
    tile
}

/// Зерно бумаги плитками [`grain_tile`] по `rect` — только там, где
/// сейчас рисуют (кадр обоев перерисовывает лишь круг).
pub fn paint_grain(painter: &mut Painter, tile: &Arc<Pixmap>, rect: Rect) {
    let side = f64::from(GRAIN_TILE);
    let area = painter.visible().intersect(rect);
    let mut y = rect.y0 + ((area.y0 - rect.y0) / side).floor().max(0.0) * side;
    while y < area.y1 {
        let mut x = rect.x0 + ((area.x0 - rect.x0) / side).floor().max(0.0) * side;
        while x < area.x1 {
            painter.image_sharp(tile, Rect::new(x, y, x + side, y + side), 1.0);
            x += side;
        }
        y += side;
    }
}

/// Метка стадии: латинское имя, «номер / всего · название».
pub fn stage_labels(stage: Stage) -> (String, String) {
    let n = Stage::ALL.iter().position(|s| *s == stage).unwrap_or(0) + 1;
    (
        stage.name().to_uppercase(),
        format!(
            "{} / {} · {}",
            roman(n),
            roman(Stage::ALL.len()),
            stage.title().to_uppercase()
        ),
    )
}

fn roman(n: usize) -> &'static str {
    ["", "I", "II", "III", "IV", "V", "VI"][n.min(6)]
}

/// Стиль ровно в `px` точек при любом размере шрифта темы (`font_size`):
/// надписи рисунка — часть картинки, они меряются кругом и экраном, а не
/// «Размером текста» интерфейса. Иначе крупный шрифт удлинял девиз так,
/// что он наезжал сам на себя, а строки подписи — друг на друга.
fn style(font_size: f64, base: TextStyle, px: f64, spacing_px: f64, weight: f32) -> TextStyle {
    TextStyle {
        scale: (px / font_size) as f32,
        spacing: (spacing_px / px) as f32,
        weight,
        ..base
    }
}

/// Девиз дугой: контуры букв, каждая со своим поворотом.
fn motto_path(cx: &mut Cx, k: f64) -> BezPath {
    let font_size = f64::from(cx.theme.font.size);
    let st = style(font_size, TextStyle::TAG, 9.0 * k, 6.0 * k, 400.0);
    let probe = |cx: &mut Cx, s: &str| f64::from(cx.styled(s, st, Rgba([0; 4])).width());
    let step = probe(cx, "MM") - probe(cx, "M");
    let r = MOTTO_R * k;
    let mut out = BezPath::new();
    for (i, ch) in MOTTO.chars().enumerate() {
        if ch == ' ' {
            continue;
        }
        let layout = cx.styled(&ch.to_string(), st, Rgba([0; 4]));
        let base = layout
            .lines()
            .next()
            .map_or(0.0, |l| f64::from(l.metrics().baseline));
        // Середина клетки буквы на дуге.
        let a = MOTTO_START + (i as f64 + 0.5) * step / r;
        let at = Point::new(r * a.cos(), r * a.sin());
        let place = Affine::translate(at.to_vec2())
            * Affine::rotate(a + TAU / 4.0)
            * Affine::translate((-(step - 6.0 * k) / 2.0, -base));
        out.extend(place * glyph_outlines(&layout));
    }
    out
}

/// Знаки стихий вектором: огонь, вода, воздух, земля.
fn elements_path(k: f64) -> BezPath {
    let mut path = BezPath::new();
    let tri = |path: &mut BezPath, c: Point, up: bool, bar: bool| {
        let s = if up { 1.0 } else { -1.0 };
        path.move_to(c + (0.0, -9.5 * s * k));
        path.line_to(c + (11.0 * k, 9.5 * s * k));
        path.line_to(c + (-11.0 * k, 9.5 * s * k));
        path.close_path();
        if bar {
            seg(path, c + (-5.5 * k, 0.0), c + (5.5 * k, 0.0));
        }
    };
    let r = ELEMENTS * k;
    tri(&mut path, Point::new(0.0, -r), true, false); // огонь
    tri(&mut path, Point::new(0.0, r), false, false); // вода
    tri(&mut path, Point::new(r, 0.0), true, true); // воздух
    tri(&mut path, Point::new(-r, 0.0), false, true); // земля
    path
}

fn circle(r: f64) -> BezPath {
    Circle::new(Point::ORIGIN, r).to_path(0.1)
}

/// Деления по кольцу: `n` штук длиной `len` вокруг радиуса `r`.
fn ticks(r: f64, len: f64, n: usize, a0: f64) -> BezPath {
    let mut path = BezPath::new();
    for k in 0..n {
        let a = a0 + k as f64 * TAU / n as f64;
        let (s, c) = a.sin_cos();
        seg(
            &mut path,
            Point::new((r - len / 2.0) * c, (r - len / 2.0) * s),
            Point::new((r + len / 2.0) * c, (r + len / 2.0) * s),
        );
    }
    path
}

/// Всё неподвижное, готовое к рисованию.
pub struct SignArt {
    /// Для чего построено: радиус пояса и размер экрана.
    key: (f64, f64, f64),
    k: f64,
    sign: Option<BezPath>,
    circles: BezPath,
    elements: BezPath,
    motto: Option<BezPath>,
    construction: Option<Construction>,
    axes: Option<BezPath>,
    grain: Option<Arc<Pixmap>>,
    caption: Option<Caption>,
    note: Option<Note>,
}

struct Construction {
    solid: BezPath,
    dashed: BezPath,
    lines: BezPath,
}

/// Повороты шкал, радианы: мелкой и крупной.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Turn {
    pub small: f64,
    pub large: f64,
}

impl Turn {
    /// Обои: шкалы медленно вращаются, `t` — секунды от начала.
    pub fn at(t: f64) -> Self {
        let rpm = TAU / 60.0;
        Self {
            small: t * SMALL_SPEED * rpm,
            large: t * LARGE_SPEED * rpm,
        }
    }
}

/// Одно деление мелкой шкалы, радианы: на столько поворачивается крупная
/// шкала блокировки с каждым знаком пароля.
pub const TICK: f64 = TAU / 72.0;

/// Знак `kind` штрихом, как в середине круга, но любого размера: `k` —
/// масштаб от макета (у круга — радиус пояса / 575), середина — в начале
/// координат. Ширина штриха — [`sign_stroke`] с тем же `k`.
pub fn sign_path(kind: SignKind, k: f64) -> BezPath {
    Affine::scale(k) * geometry(kind).sign
}

/// Перо знака: толстое, углы острые, концы срезаны.
pub fn sign_stroke(k: f64) -> Stroke {
    Stroke::new(16.0 * k)
        .with_join(Join::Miter)
        .with_caps(Cap::Butt)
}

struct Caption {
    name: Layout<Rgba>,
    meaning: Layout<Rgba>,
    glyph: Layout<Rgba>,
    code: Layout<Rgba>,
    /// Сдвиг знака: он из другого шрифта, у него своя высота строки, а
    /// середина его рисунка должна быть вровень с серединой букв.
    glyph_dy: f64,
}

struct Note {
    stage: Layout<Rgba>,
    number: Layout<Rgba>,
}

impl SignArt {
    pub fn key(&self) -> (f64, f64, f64) {
        self.key
    }

    pub fn new(
        cx: &mut Cx,
        kind: SignKind,
        number: u64,
        big: f64,
        screen: (f64, f64),
        parts: Parts,
    ) -> Self {
        let k = big / BELT;
        let font_size = f64::from(cx.theme.font.size);
        // Подписи считаются от размера экрана, а не круга.
        let sc = (screen.0.min(screen.1) / 1440.0).clamp(0.5, 2.0);
        let c: Colors = cx.theme.colors.clone();
        let geo = geometry(kind);
        let scaled = |path: &BezPath| Affine::scale(k) * path.clone();
        let mut circles = BezPath::new();
        for r in [OUTER, BELT, INNER] {
            circles.extend(circle(r * k));
        }
        let construction = parts.construction.then(|| {
            let a = geo.anchor;
            let mut lines = BezPath::new();
            for l in &geo.lines {
                seg(&mut lines, l[0], l[1]);
            }
            for y in &geo.levels {
                let [p, q] = chord(*y);
                seg(&mut lines, p, q);
            }
            Construction {
                solid: Affine::translate(a.to_vec2() * k) * circle(geo.solid * k),
                dashed: Affine::translate(a.to_vec2() * k) * circle(geo.dashed * k),
                lines: scaled(&lines),
            }
        });
        let axes = parts.axes.then(|| {
            let mut axes = BezPath::new();
            seg(&mut axes, Point::new(0.0, -558.0), Point::new(0.0, 558.0));
            seg(&mut axes, Point::new(-558.0, 0.0), Point::new(558.0, 0.0));
            scaled(&axes)
        });
        let mut caption = parts.caption.then(|| Caption {
            name: cx.styled(
                kind.name(),
                style(font_size, TextStyle::DISPLAY, 104.0 * sc, 0.0, 300.0),
                c.text_strong,
            ),
            meaning: cx.styled(
                kind.meaning(),
                style(font_size, TextStyle::TAG, 13.0 * sc, 4.0 * sc, 400.0),
                c.text,
            ),
            glyph: cx.styled(
                kind.glyph(),
                style(font_size, TextStyle::SYMBOL, 10.0 * sc, 0.0, 400.0),
                c.text_faint,
            ),
            code: cx.styled(
                &format!("{} · КРУГ № {} · ПРОЦЕДУРНЫЕ", kind.code(), number % 1000),
                style(font_size, TextStyle::TAG, 10.0 * sc, 3.0 * sc, 400.0),
                c.text_faint,
            ),
            glyph_dy: 0.0,
        });
        if let Some(cap) = &mut caption {
            let middle = |l: &Layout<Rgba>| ink_bounds(l).map_or(0.0, |b| b.center().y);
            cap.glyph_dy = middle(&cap.code) - middle(&cap.glyph);
        }
        let note = parts.margin_note.then(|| {
            let (name, number) = stage_labels(cx.theme.stage);
            Note {
                stage: cx.styled(
                    &name,
                    style(font_size, TextStyle::TAG, 9.0 * sc, 5.0 * sc, 400.0),
                    c.text_muted,
                ),
                number: cx.styled(
                    &number,
                    style(font_size, TextStyle::TAG, 9.0 * sc, 2.0 * sc, 400.0),
                    c.text_faint,
                ),
            }
        });
        Self {
            key: (big, screen.0, screen.1),
            k,
            sign: parts.sign.then(|| scaled(&geo.sign)),
            circles,
            elements: elements_path(k),
            motto: parts.motto.then(|| motto_path(cx, k)),
            construction,
            axes,
            grain: parts.grain.then(|| Arc::new(grain_tile(c.text))),
            caption,
            note,
        }
    }

    /// Нарисовать: `center` — середина круга, `t` — секунды от начала.
    pub fn paint(&self, painter: &mut Painter, c: &Colors, rect: Rect, center: Point, t: f64) {
        self.paint_turned(painter, c, rect, center, Turn::at(t), 1.0);
    }

    /// Нарисовать со шкалами, повёрнутыми на `turn`; знак в середине — с
    /// непрозрачностью `sign` (0 — не виден: появление блокировки).
    pub fn paint_turned(
        &self,
        painter: &mut Painter,
        c: &Colors,
        rect: Rect,
        center: Point,
        turn: Turn,
        sign: f64,
    ) {
        self.paint_drawn(painter, c, rect, center, turn, sign, 1.0);
    }

    /// Как [`SignArt::paint_turned`], но круг обведён только на долю
    /// `drawn` — от верха вниз в обе стороны; подписи — настолько же
    /// прозрачны.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_drawn(
        &self,
        painter: &mut Painter,
        c: &Colors,
        rect: Rect,
        center: Point,
        turn: Turn,
        sign: f64,
        drawn: f64,
    ) {
        let k = self.k;
        let sc = (rect.width().min(rect.height()) / 1440.0).clamp(0.5, 2.0);
        if let Some(tile) = &self.grain {
            paint_grain(painter, tile, rect);
        }
        let circle = |p: &mut Painter| {
            p.stroke_path(&self.circles, Stroke::new(1.0), c.line);
            // Шкалы: поворачиваются только они.
            p.stroke_path(
                &ticks(SCALE * k, 12.0 * k, 72, turn.small),
                Stroke::new(2.0),
                c.line,
            );
            p.stroke_path(
                &ticks(SCALE * k, 26.0 * k, 12, turn.large),
                Stroke::new(2.5),
                c.line_strong,
            );
            if let Some(cn) = &self.construction {
                p.stroke_path(&cn.lines, Stroke::new(1.0), c.line);
                p.stroke_path(&cn.solid, Stroke::new(1.0), c.line);
                p.stroke_path(
                    &cn.dashed,
                    Stroke::new(1.0).with_dashes(0.0, [3.0, 5.0]),
                    c.line,
                );
            }
            if let Some(axes) = &self.axes {
                p.stroke_path(axes, Stroke::new(1.0).with_dashes(0.0, [2.0, 6.0]), c.line);
            }
            if let Some(path) = &self.sign
                && sign > 0.0
            {
                p.faded(sign.min(1.0), |p| {
                    p.stroke_path(path, sign_stroke(k), c.text_strong);
                });
            }
            p.stroke_path(&self.elements, Stroke::new(1.5), c.text_faint);
            if let Some(motto) = &self.motto {
                p.fill_path(motto, c.text_faint);
            }
        };
        painter.shifted(center.x, center.y, |p| {
            if drawn >= 1.0 {
                return circle(p);
            }
            if drawn <= 0.0 {
                return;
            }
            let far = rect.width() + rect.height();
            let sweep = std::f64::consts::PI * drawn;
            let up = -std::f64::consts::FRAC_PI_2;
            let mut wedge = BezPath::new();
            wedge.move_to((0.0, 0.0));
            let from = up - sweep;
            wedge.line_to((far * from.cos(), far * from.sin()));
            wedge.extend(
                Sweep::new((0.0, 0.0), (far, far), from, 2.0 * sweep, 0.0).append_iter(0.1),
            );
            wedge.close_path();
            p.clipped_path(&wedge, circle);
        });
        painter.faded(drawn, |painter| self.paint_notes(painter, c, rect, sc));
    }

    /// Подпись знака и метка стадии на полях.
    fn paint_notes(&self, painter: &mut Painter, c: &Colors, rect: Rect, sc: f64) {
        if let Some(cap) = &self.caption {
            let x = rect.x0 + 64.0 * sc;
            let y = rect.y1 - 260.0 * sc;
            painter.text(&cap.name, x, y);
            painter.text(&cap.meaning, x, y + 128.0 * sc);
            let line = y + 156.0 * sc;
            painter.text(&cap.glyph, x, line + cap.glyph_dy);
            painter.text(
                &cap.code,
                x + f64::from(cap.glyph.width()) + 12.0 * sc,
                line,
            );
        }
        if let Some(note) = &self.note {
            let right = rect.x1 - 64.0 * sc;
            let top = rect.y1 - 107.0 * sc;
            painter.fill(
                Rect::new(right - 48.0 * sc, top, right, top + 1.0),
                0.0,
                c.line_strong,
            );
            painter.text(
                &note.stage,
                right - f64::from(note.stage.width()),
                top + 11.0 * sc,
            );
            painter.text(
                &note.number,
                right - f64::from(note.number.width()),
                top + 32.0 * sc,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_is_centered_on_the_circle() {
        for kind in SignKind::ALL {
            let b = geometry(kind).sign.bounding_box();
            assert!(b.center().to_vec2().hypot() < 0.5, "{kind:?}: {b:?}");
            // Знак внутри внутреннего круга.
            assert!(
                b.width() < INNER * 2.0 && b.height() < INNER * 2.0,
                "{kind:?}"
            );
        }
        // Сера — как в макете: треугольник 440 шириной, 651 высотой.
        let b = geometry(SignKind::Sulfur).sign.bounding_box();
        assert!((b.width() - 440.0).abs() < 0.5 && (b.height() - 651.0).abs() < 0.5);
    }

    #[test]
    fn planets_fill_the_middle_alike() {
        // Планеты — примерно одного роста: ни одна не теряется в круге и не
        // залезает на шкалы.
        for kind in [
            SignKind::Moon,
            SignKind::Mars,
            SignKind::Mercury,
            SignKind::Jupiter,
            SignKind::Venus,
            SignKind::Saturn,
            SignKind::Sun,
        ] {
            let b = geometry(kind).sign.bounding_box();
            let side = b.width().max(b.height());
            assert!((360.0..=600.0).contains(&side), "{kind:?}: {b:?}");
            // Со штрихом — внутри внутреннего круга.
            let reach = (b.width().hypot(b.height()) / 2.0) + 8.0;
            assert!(reach < SCALE, "{kind:?}: {reach}");
        }
        // Марс — как в макете: около 400 × 400, круг слева внизу.
        let geo = geometry(SignKind::Mars);
        let b = geo.sign.bounding_box();
        assert!((b.width() - 393.0).abs() < 2.0 && (b.height() - 396.0).abs() < 2.0);
        assert!(geo.anchor.x < 0.0 && geo.anchor.y > 0.0);
        let path = sign_path(SignKind::Mars, 0.25);
        assert!((path.bounding_box().width() - b.width() / 4.0).abs() < 0.5);
    }

    #[test]
    fn construction_ends_on_the_inner_circle() {
        for kind in SignKind::ALL {
            for l in geometry(kind).lines {
                for p in l {
                    assert!((p.to_vec2().hypot() - INNER).abs() < 1e-6, "{kind:?}");
                }
            }
        }
        let [a, b] = chord(100.0);
        assert!((a.to_vec2().hypot() - INNER).abs() < 1e-6 && a.x == -b.x);
    }

    #[test]
    fn art_text_ignores_the_theme_font_size() {
        // Девиз и подпись — часть рисунка: «Размер текста» 13 или 15 —
        // те же точки, иначе девиз не помещается в свою дугу.
        for font_size in [11.0_f64, 13.0, 15.0, 20.0] {
            let st = style(font_size, TextStyle::TAG, 9.0, 6.0, 400.0);
            let px = font_size * f64::from(st.scale);
            assert!((px - 9.0).abs() < 1e-4, "при {font_size}: {px} точек");
            assert!((f64::from(st.spacing) - 6.0 / 9.0).abs() < 1e-6);
        }
    }

    #[test]
    fn grain_is_deterministic_and_not_flat() {
        let ink = Rgba([224, 208, 171, 255]);
        let (a, b) = (grain_tile(ink), grain_tile(ink));
        assert_eq!(a.data_as_u8_slice(), b.data_as_u8_slice());
        let lit = a.data_as_u8_slice().chunks(4).filter(|p| p[3] > 0).count();
        let all = usize::from(GRAIN_TILE).pow(2);
        // Каждая пятая точка, как в макете.
        assert!(lit > all * 3 / 20 && lit < all / 4, "{lit} из {all}");
        // На листе nigredo точка светлее на 3–4 уровня, не больше.
        let paper = [0x1e_u8, 0x20, 0x20];
        for p in a.data_as_u8_slice().chunks(4).filter(|p| p[3] > 0) {
            for (i, bg) in paper.iter().enumerate() {
                let out = f64::from(p[i]) + f64::from(*bg) * (1.0 - f64::from(p[3]) / 255.0);
                let lift = out.round() - f64::from(*bg);
                assert!((0.0..=4.0).contains(&lift), "точка светлее на {lift}");
            }
        }
    }

    #[test]
    fn stage_labels_follow_the_stage() {
        assert_eq!(
            stage_labels(Stage::Nigredo),
            ("NIGREDO".into(), "I / IV · ЧЁРНОЕ ДЕЛАНИЕ".into())
        );
        assert_eq!(stage_labels(Stage::Rubedo).1, "IV / IV · КРАСНОЕ ДЕЛАНИЕ");
        let names: std::collections::HashSet<_> =
            Stage::ALL.iter().map(|s| stage_labels(*s).0).collect();
        assert_eq!(names.len(), 4);
    }

    #[test]
    fn auto_sign_covers_all_three() {
        let kinds: std::collections::HashSet<_> =
            (0..3).map(|n| SignChoice::Auto.resolve(n)).collect();
        assert_eq!(kinds.len(), 3);
        assert_eq!(SignChoice::default().resolve(7), SignKind::Sulfur);
    }
}
