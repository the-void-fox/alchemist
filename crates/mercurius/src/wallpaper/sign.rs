//! Вид обоев «большой знак» (`style = "sign"`): один алхимический знак
//! (сера, ртуть или соль) толстым штрихом в середине круга, вокруг —
//! построение, шкалы с делениями, девиз дугой, знаки стихий, подпись и
//! метка стадии на полях. Рисунок по макету 2560×1440; размеры в коде
//! «макетные» и масштабируются от радиуса пояса девиза.
//!
//! Неподвижное (знак, построение, девиз, зерно, подписи) считается один
//! раз на размер экрана и лежит готовыми путями и вёрстками; каждый кадр
//! пересчитываются только деления шкал — они медленно вращаются.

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
    kurbo::{Affine, BezPath, Cap, Circle, Join, Point, Rect, Shape, Stroke, Vec2},
};

/// Радиус пояса девиза в макете: от него считается масштаб.
const BELT: f64 = 575.0;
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
/// Зерно: сторона плитки, доля закрашенных точек, цвет чернил и слой.
const GRAIN_TILE: u16 = 256;
const GRAIN_DENSITY: f64 = 0.5;
const GRAIN_INK: f64 = 0.04;
const GRAIN_LAYER: f64 = 0.5;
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

/// Какой знак нарисован.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SignKind {
    Sulfur,
    Mercury,
    Salt,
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
    fn name(self) -> &'static str {
        match self {
            Self::Sulfur => "Сера",
            Self::Mercury => "Ртуть",
            Self::Salt => "Соль",
        }
    }
    fn meaning(self) -> &'static str {
        match self {
            Self::Sulfur => "СЕРА — ДУША ВЕЩЕСТВА",
            Self::Mercury => "РТУТЬ — ДУХ ВЕЩЕСТВА",
            Self::Salt => "СОЛЬ — ТЕЛО ВЕЩЕСТВА",
        }
    }
    fn glyph(self) -> &'static str {
        match self {
            Self::Sulfur => "🜍",
            Self::Mercury => "☿",
            Self::Salt => "🜔",
        }
    }
    fn code(self) -> &'static str {
        match self {
            Self::Sulfur => "U+1F70D",
            Self::Mercury => "U+263F",
            Self::Salt => "U+1F714",
        }
    }
}

/// Какие части рисуются.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parts {
    pub motto: bool,
    pub construction: bool,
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
        // Сила точки — от половины до полной; цвет с запасом на слой.
        let a = (f64::from(ink.0[3]) / 255.0) * GRAIN_INK * GRAIN_LAYER * 2.0 * (0.5 + 0.5 * v);
        for (i, c) in ink.0[..3].iter().enumerate() {
            px[i] = (f64::from(*c) * a).round() as u8;
        }
        px[3] = (a * 255.0).round() as u8;
    }
    tile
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

fn style(base: TextStyle, px: f64, spacing_px: f64, weight: f32) -> TextStyle {
    TextStyle {
        scale: (px / 13.0) as f32,
        spacing: (spacing_px / px) as f32,
        weight,
        ..base
    }
}

/// Девиз дугой: контуры букв, каждая со своим поворотом.
fn motto_path(cx: &mut Cx, k: f64) -> BezPath {
    let st = style(TextStyle::TAG, 9.0 * k, 6.0 * k, 400.0);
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
    sign: BezPath,
    circles: BezPath,
    elements: BezPath,
    motto: Option<BezPath>,
    construction: Option<Construction>,
    grain: Option<Arc<Pixmap>>,
    caption: Option<Caption>,
    note: Option<Note>,
}

struct Construction {
    solid: BezPath,
    dashed: BezPath,
    lines: BezPath,
    axes: BezPath,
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
            let mut axes = BezPath::new();
            seg(&mut axes, Point::new(0.0, -558.0), Point::new(0.0, 558.0));
            seg(&mut axes, Point::new(-558.0, 0.0), Point::new(558.0, 0.0));
            Construction {
                solid: Affine::translate(a.to_vec2() * k) * circle(geo.solid * k),
                dashed: Affine::translate(a.to_vec2() * k) * circle(geo.dashed * k),
                lines: scaled(&lines),
                axes: scaled(&axes),
            }
        });
        let mut caption = parts.caption.then(|| Caption {
            name: cx.styled(
                kind.name(),
                style(TextStyle::DISPLAY, 104.0 * sc, 0.0, 300.0),
                c.text_strong,
            ),
            meaning: cx.styled(
                kind.meaning(),
                style(TextStyle::TAG, 13.0 * sc, 4.0 * sc, 400.0),
                c.text,
            ),
            glyph: cx.styled(
                kind.glyph(),
                style(TextStyle::SYMBOL, 10.0 * sc, 0.0, 400.0),
                c.text_faint,
            ),
            code: cx.styled(
                &format!("{} · КРУГ № {} · ПРОЦЕДУРНЫЕ", kind.code(), number % 1000),
                style(TextStyle::TAG, 10.0 * sc, 3.0 * sc, 400.0),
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
                    style(TextStyle::TAG, 9.0 * sc, 5.0 * sc, 400.0),
                    c.text_muted,
                ),
                number: cx.styled(
                    &number,
                    style(TextStyle::TAG, 9.0 * sc, 2.0 * sc, 400.0),
                    c.text_faint,
                ),
            }
        });
        Self {
            key: (big, screen.0, screen.1),
            k,
            sign: scaled(&geo.sign),
            circles,
            elements: elements_path(k),
            motto: parts.motto.then(|| motto_path(cx, k)),
            construction,
            grain: parts.grain.then(|| Arc::new(grain_tile(c.text))),
            caption,
            note,
        }
    }

    /// Нарисовать: `center` — середина круга, `t` — секунды от начала.
    pub fn paint(&self, painter: &mut Painter, c: &Colors, rect: Rect, center: Point, t: f64) {
        let k = self.k;
        let sc = (rect.width().min(rect.height()) / 1440.0).clamp(0.5, 2.0);
        if let Some(tile) = &self.grain {
            // Только плитки, что попадают в рисуемый кусок.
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
        painter.shifted(center.x, center.y, |p| {
            p.stroke_path(&self.circles, Stroke::new(1.0), c.line);
            // Шкалы: вращаются только они.
            let rpm = TAU / 60.0;
            p.stroke_path(
                &ticks(SCALE * k, 12.0 * k, 72, t * SMALL_SPEED * rpm),
                Stroke::new(2.0),
                c.line,
            );
            p.stroke_path(
                &ticks(SCALE * k, 26.0 * k, 12, t * LARGE_SPEED * rpm),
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
                p.stroke_path(
                    &cn.axes,
                    Stroke::new(1.0).with_dashes(0.0, [2.0, 6.0]),
                    c.line,
                );
            }
            p.stroke_path(
                &self.sign,
                Stroke::new(16.0 * k)
                    .with_join(Join::Miter)
                    .with_caps(Cap::Butt),
                c.text_strong,
            );
            p.stroke_path(&self.elements, Stroke::new(1.5), c.text_faint);
            if let Some(motto) = &self.motto {
                p.fill_path(motto, c.text_faint);
            }
        });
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
        for kind in [SignKind::Sulfur, SignKind::Mercury, SignKind::Salt] {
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
    fn construction_ends_on_the_inner_circle() {
        for l in geometry(SignKind::Sulfur).lines {
            for p in l {
                assert!((p.to_vec2().hypot() - INNER).abs() < 1e-6);
            }
        }
        let [a, b] = chord(100.0);
        assert!((a.to_vec2().hypot() - INNER).abs() < 1e-6 && a.x == -b.x);
    }

    #[test]
    fn grain_is_deterministic_and_not_flat() {
        let ink = Rgba([224, 208, 171, 255]);
        let (a, b) = (grain_tile(ink), grain_tile(ink));
        assert_eq!(a.data_as_u8_slice(), b.data_as_u8_slice());
        let lit = a.data_as_u8_slice().chunks(4).filter(|p| p[3] > 0).count();
        let all = usize::from(GRAIN_TILE).pow(2);
        assert!(lit > all / 5 && lit < all * 4 / 5, "{lit} из {all}");
        // Слабое: не больше 4 % чернил.
        assert!(a.data_as_u8_slice().chunks(4).all(|p| p[3] <= 11));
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
