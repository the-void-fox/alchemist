//! Как течёт: где в этот миг плашки, перешейки и капли. Чистая арифметика
//! по раскадровке — время в миллисекундах раскадровки, координаты монитора.

use alchemist_api::{Effect, Rect, Size, Uniform};

use crate::Look;

/// Сколько длится каждая сцена раскадровки, мс.
pub const PANEL: f32 = 760.0;
pub const CARD: f32 = 640.0;
pub const WINDOW: f32 = 640.0;
pub const DROP: f32 = 360.0;
pub const CLOSE: f32 = 300.0;

const BODIES: usize = 6;
const NECKS: usize = 3;
const DROPS: usize = 4;
/// Скругление готовой плашки: дальше её край рисует она сама.
const RADIUS: f32 = 2.0;
/// Насколько форма может вылезти за готовую плашку: проскок, рябь, капли.
const SPILL: i32 = 110;

pub fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Плавная ступенька от `a` к `b`.
pub fn step(a: f32, b: f32, x: f32) -> f32 {
    let x = ((x - a) / (b - a)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Пружина 0→1 за `ms`; `damping` 1 — без проскока. Остаток к концу
/// убирается по ходу: последний кадр — ровно на месте.
pub fn spring(t: f32, ms: f32, damping: f32) -> f32 {
    let w = 5.2 / (damping * ms);
    let left = |t: f32| {
        if damping >= 1.0 {
            return (-w * t).exp() * (1.0 + w * t);
        }
        let d = w * (1.0 - damping * damping).sqrt();
        (-damping * w * t).exp() * ((d * t).cos() + damping * w / d * (d * t).sin())
    };
    let t = t.clamp(0.0, ms);
    1.0 - left(t) + left(ms) * t / ms
}

/// Стенка, из которой течёт: край экрана, панели или соседнего окна.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wall {
    pub side: Side,
    /// Где она: координата по своей оси.
    pub at: f32,
}

/// С какой стороны от плашки стенка.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

impl Side {
    const ALL: [Self; 4] = [Self::Top, Self::Bottom, Self::Left, Self::Right];

    fn vertical(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }
}

impl Wall {
    /// Ближайший к плашке край монитора и сколько до него.
    pub fn edge(plate: Rect, monitor: Size) -> (Self, i32) {
        let gaps = [
            plate.y,
            monitor.h - plate.y - plate.h,
            plate.x,
            monitor.w - plate.x - plate.w,
        ];
        let at = [0, monitor.h, 0, monitor.w];
        let i = (0..4).min_by_key(|&i| gaps[i]).unwrap_or(0);
        let wall = Self {
            side: Side::ALL[i],
            at: at[i] as f32,
        };
        (wall, gaps[i])
    }

    /// Край `source`, обращённый к плашке. `None` — плашка на нём лежит.
    pub fn facing(plate: Rect, source: Rect) -> Option<Self> {
        let (right, bottom) = (source.x + source.w, source.y + source.h);
        let gaps = [
            plate.y - bottom,
            source.y - plate.y - plate.h,
            plate.x - right,
            source.x - plate.x - plate.w,
        ];
        let at = [bottom, source.y, right, source.x];
        let i = (0..4).max_by_key(|&i| gaps[i]).unwrap_or(0);
        (gaps[i] >= -8).then(|| Self {
            side: Side::ALL[i],
            at: at[i] as f32,
        })
    }

    /// Точка на расстоянии `u` от стенки и `v` вдоль неё.
    fn point(self, u: f32, v: f32) -> [f32; 2] {
        match self.side {
            Side::Top => [v, self.at + u],
            Side::Bottom => [v, self.at - u],
            Side::Left => [self.at + u, v],
            Side::Right => [self.at - u, v],
        }
    }

    /// Прямоугольник: от стенки `u0..u1`, вдоль `v0..v1`.
    fn local(self, r: Rect) -> (f32, f32, f32, f32) {
        let (x0, y0) = (r.x as f32, r.y as f32);
        let (x1, y1) = (x0 + r.w as f32, y0 + r.h as f32);
        match self.side {
            Side::Top => (y0 - self.at, y1 - self.at, x0, x1),
            Side::Bottom => (self.at - y1, self.at - y0, x0, x1),
            Side::Left => (x0 - self.at, x1 - self.at, y0, y1),
            Side::Right => (self.at - x1, self.at - x0, y0, y1),
        }
    }

    /// Плашка: середина `u`, `v` и половины сторон.
    fn body(self, u: f32, v: f32, hu: f32, hv: f32) -> [f32; 4] {
        let [x, y] = self.point(u, v);
        if self.side.vertical() {
            [x, y, hv, hu]
        } else {
            [x, y, hu, hv]
        }
    }

    fn neck(self, from: (f32, f32), to: (f32, f32)) -> [f32; 4] {
        let (a, b) = (self.point(from.0, from.1), self.point(to.0, to.1));
        [a[0], a[1], b[0], b[1]]
    }

    fn plane(self, k: f32) -> [f32; 4] {
        match self.side {
            Side::Top => [0.0, 1.0, self.at, k],
            Side::Bottom => [0.0, -1.0, -self.at, k],
            Side::Left => [1.0, 0.0, self.at, k],
            Side::Right => [-1.0, 0.0, -self.at, k],
        }
    }

    /// Часть `area` по эту сторону стенки: за ней — чужое.
    fn cut(self, area: Rect) -> Rect {
        let at = self.at.round() as i32;
        let (x1, y1) = (area.x + area.w, area.y + area.h);
        match self.side {
            Side::Top => {
                let y = area.y.max(at);
                Rect::new(area.x, y, area.w, y1 - y)
            }
            Side::Bottom => Rect::new(area.x, area.y, area.w, y1.min(at) - area.y),
            Side::Left => {
                let x = area.x.max(at);
                Rect::new(x, area.y, x1 - x, area.h)
            }
            Side::Right => Rect::new(area.x, area.y, x1.min(at) - area.x, area.h),
        }
    }
}

/// Всё, что рисует шейдер в одном кадре.
#[derive(Clone, Debug, Default)]
struct Frame {
    bodies: Vec<([f32; 4], [f32; 2])>,
    wall: Option<(Wall, f32)>,
    film: [f32; 4],
    necks: Vec<([f32; 4], [f32; 4])>,
    drops: Vec<[f32; 4]>,
    wobble: f32,
    /// Ещё жидкая: черта ярче.
    wet: f32,
    /// Видно содержимое плашек и то, что вокруг них.
    text: f32,
    rest: f32,
}

macro_rules! names {
    ($name:literal: $($i:literal)*) => { [$(concat!($name, "[", $i, "]")),*] };
}
const BODY: [&str; BODIES] = names!("body": 0 1 2 3 4 5);
const SOFT: [&str; BODIES] = names!("soft": 0 1 2 3 4 5);
const PLATE: [&str; BODIES] = names!("plate": 0 1 2 3 4 5);
const NECK: [&str; NECKS] = names!("neck": 0 1 2);
const THICK: [&str; NECKS] = names!("thick": 0 1 2);
const DROP_AT: [&str; DROPS] = names!("drop": 0 1 2 3);

impl Frame {
    fn effect(self, plates: &[Rect], monitor: Size, look: &Look) -> Effect {
        let mut out: Vec<(&'static str, Uniform)> = Vec::with_capacity(48);
        let body = |i: usize| self.bodies.get(i).copied().unwrap_or_default();
        for i in 0..BODIES {
            out.push((BODY[i], body(i).0.into()));
            out.push((SOFT[i], body(i).1.into()));
            let p = plates.get(i).copied().unwrap_or_default();
            let p = [p.x as f32, p.y as f32, p.w as f32, p.h as f32];
            out.push((PLATE[i], p.into()));
        }
        for i in 0..NECKS {
            let (at, thick) = self.necks.get(i).copied().unwrap_or_default();
            out.push((NECK[i], at.into()));
            out.push((THICK[i], thick.into()));
        }
        for (i, name) in DROP_AT.into_iter().enumerate() {
            let drop = self.drops.get(i).copied().unwrap_or([0.0, 0.0, 0.0, 1.0]);
            out.push((name, drop.into()));
        }
        let count = |n: usize, max: usize| Uniform::Float(n.min(max) as f32);
        out.push(("bodies", count(self.bodies.len(), BODIES)));
        out.push(("plates", count(plates.len(), BODIES)));
        out.push(("necks", count(self.necks.len(), NECKS)));
        out.push(("drops", count(self.drops.len(), DROPS)));
        let plane = (self.wall).map_or([0.0, 0.0, 0.0, -1.0], |(w, k)| w.plane(k.max(0.0)));
        out.push(("wall", plane.into()));
        out.push(("film", self.film.into()));
        let flags = [self.wobble * look.wobble, look.line, self.wet, self.text];
        out.push(("look", flags.into()));
        out.push(("rest", self.rest.into()));
        out.push(("fill", look.fill.into()));
        out.push(("ink", look.ink.into()));

        let mut area = union(plates);
        area = Rect::new(
            area.x - SPILL,
            area.y - SPILL,
            area.w + 2 * SPILL,
            area.h + 2 * SPILL,
        );
        if let Some((wall, _)) = self.wall {
            // От самой стенки, как бы далеко плашка от неё ни была.
            let [x, y] = wall.point(0.0, 0.0);
            area = match wall.side {
                Side::Top | Side::Bottom => span(area, None, Some(y)),
                Side::Left | Side::Right => span(area, Some(x), None),
            };
            area = wall.cut(area);
        }
        Effect {
            shader: include_str!("shape.glsl"),
            uniforms: out,
            area: clip(area, monitor),
            content: self.text > 0.0 || self.rest > 0.0,
        }
    }
}

/// Прямоугольник, который дотягивается до `x` и `y`.
fn span(r: Rect, x: Option<f32>, y: Option<f32>) -> Rect {
    let (mut x0, mut y0, mut x1, mut y1) = (r.x, r.y, r.x + r.w, r.y + r.h);
    if let Some(x) = x.map(|x| x.round() as i32) {
        (x0, x1) = (x0.min(x), x1.max(x));
    }
    if let Some(y) = y.map(|y| y.round() as i32) {
        (y0, y1) = (y0.min(y), y1.max(y));
    }
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

fn clip(r: Rect, monitor: Size) -> Rect {
    let (x0, y0) = (r.x.max(0), r.y.max(0));
    let (x1, y1) = ((r.x + r.w).min(monitor.w), (r.y + r.h).min(monitor.h));
    Rect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

pub fn union(rects: &[Rect]) -> Rect {
    let mut out = rects.first().copied().unwrap_or_default();
    for r in rects {
        let (x1, y1) = (
            (out.x + out.w).max(r.x + r.w),
            (out.y + out.h).max(r.y + r.h),
        );
        (out.x, out.y) = (out.x.min(r.x), out.y.min(r.y));
        (out.w, out.h) = (x1 - out.x, y1 - out.y);
    }
    out
}

/// То, что вокруг плашки, видно вместе с её содержимым: рамка окна не
/// ждёт на месте, пока окно туда дотечёт.
pub fn as_one(effect: &mut Effect) {
    let value = |name| effect.uniforms.iter().find(|(n, _)| *n == name);
    let Some(&(_, Uniform::Vec4([.., text]))) = value("look") else {
        return;
    };
    for (name, value) in &mut effect.uniforms {
        if *name == "rest" {
            *value = text.into();
        }
    }
    effect.content = text > 0.0;
}

/// Не больше, чем знает шейдер: лишние — одной плашкой.
pub fn few(mut plates: Vec<Rect>) -> Vec<Rect> {
    if plates.len() > BODIES {
        let rest = union(&plates.split_off(BODIES - 1));
        plates.push(rest);
    }
    plates
}

/// Капли: где сорвалась, радиус, когда и сколько живёт. Падают вниз и тают.
fn drips(look: &Look, t: f32, items: &[([f32; 2], f32, f32, f32)]) -> Vec<[f32; 4]> {
    if look.drops <= 0.0 {
        return Vec::new();
    }
    (items.iter())
        .filter_map(|&([x, y], r, start, life)| {
            let q = (t - start) / life;
            (0.0..1.0).contains(&q).then(|| {
                let y = y + 60.0 * q + 230.0 * q * q * life / 420.0;
                let r = r * look.drops * (1.0 - q.powf(2.2));
                [x, y, r, 1.0 + 0.45 * (q * 2.0).min(1.0)]
            })
        })
        .collect()
}

/// Панель: край экрана набухает, из него вытягиваются плашки.
pub fn panel(t: f32, wall: Wall, plates: &[Rect], monitor: Size, look: &Look) -> Effect {
    let level = 8.0 * step(0.0, 130.0, t) * (1.0 - step(300.0, 560.0, t));
    let sticky = 46.0 * (1.0 - step(330.0, 640.0, t));
    let middle = if wall.side.vertical() {
        monitor.w as f32 / 2.0
    } else {
        monitor.h as f32 / 2.0
    };
    let mut bodies = Vec::new();
    let mut lowest = Vec::new();
    for (i, plate) in plates.iter().enumerate() {
        let (u0, u1, v0, v1) = wall.local(*plate);
        let (cv, hv, hu) = ((v0 + v1) / 2.0, (v1 - v0) / 2.0, (u1 - u0) / 2.0);
        // Середина — первой, края — следом.
        let late = 70.0 * ((cv - middle).abs() / middle).min(1.0);
        let a = t - 60.0 - late;
        let p = spring(a, 600.0, look.damping(0.55));
        let q = spring(a - 30.0, 560.0, look.damping(0.68));
        let u = mix(-34.0, (u0 + u1) / 2.0, p);
        let body = wall.body(
            u,
            cv,
            mix(24.0, hu, step(0.0, 1.0, q)),
            mix(hv.min(30.0), hv, q).max(6.0),
        );
        let radius = mix(26.0, RADIUS, step(0.5, 1.0, q));
        bodies.push((body, [radius, t / 70.0 + i as f32]));
        lowest.push((plate.y as f32 + plate.h as f32 + 3.0, *plate));
    }
    // Капли — с краёв крайних плашек; у панели внизу падать некуда.
    let mut items = Vec::new();
    if wall.side != Side::Bottom
        && let (Some(first), Some(last)) = (lowest.first(), lowest.last())
    {
        let at = |(y, r): &(f32, Rect), k: f32| [r.x as f32 + r.w as f32 * k, *y];
        items = vec![
            (at(last, 0.13), 6.5, 250.0, 380.0),
            (at(last, 0.88), 5.0, 285.0, 340.0),
            (at(first, 0.6), 5.5, 300.0, 330.0),
        ];
    }
    let text = step(430.0, 700.0, t);
    Frame {
        bodies,
        wall: Some((wall, sticky)),
        // Под конец плёнка уходит за край: иначе между ним и плашкой
        // вспыхнула бы черта.
        film: [
            level - 34.0 * step(400.0, 600.0, t),
            level * 0.5,
            t / 90.0,
            0.0,
        ],
        drops: drips(look, t, &items),
        wobble: 2.2 * (1.0 - step(260.0, 620.0, t)),
        wet: 1.0 - step(360.0, 740.0, t),
        text,
        rest: text,
        ..Frame::default()
    }
    .effect(plates, monitor, look)
}

/// Панель уходит туда, откуда вышла.
pub fn panel_away(t: f32, wall: Wall, plates: &[Rect], monitor: Size, look: &Look) -> Effect {
    let p = 1.0 - step(0.0, 1.0, (t / CLOSE).powf(1.5));
    let bodies = (plates.iter().enumerate())
        .map(|(i, plate)| {
            let (u0, u1, v0, v1) = wall.local(*plate);
            let hu = (u1 - u0) / 2.0;
            let u = mix(-hu - 2.0, u0 + hu, p);
            let body = wall.body(u, (v0 + v1) / 2.0, hu, (v1 - v0) / 2.0 * mix(0.7, 1.0, p));
            (body, [mix(26.0, RADIUS, p), t / 60.0 + i as f32])
        })
        .collect();
    let wet = step(0.0, 120.0, t);
    let text = 1.0 - step(0.0, 110.0, t);
    Frame {
        bodies,
        wall: Some((wall, 30.0 * wet)),
        wobble: 1.5 * wet,
        wet,
        text,
        rest: text,
        ..Frame::default()
    }
    .effect(plates, monitor, look)
}

/// Меню или карточка: капля из стенки у точки `from`, перешеек рвётся.
pub fn card(t: f32, wall: Wall, from: f32, plates: &[Rect], monitor: Size, look: &Look) -> Effect {
    let whole = union(plates);
    let (u0, u1, v0, v1) = wall.local(whole);
    let (cv, hv, hu) = ((v0 + v1) / 2.0, (v1 - v0) / 2.0, (u1 - u0) / 2.0);
    let p = spring(t - 20.0, 560.0, look.damping(0.56));
    let q = spring(t - 90.0, 540.0, look.damping(0.66));
    let v = mix(from, cv, q);
    let half = (mix(12.0, hv, q)).max(4.0);
    let tall = (mix(10.0, hu, mix(p, q, 0.35))).max(4.0);
    let near = mix(-u0.max(8.0), u0, p);
    let hold = 1.0 - step(150.0, 300.0, t);
    let mut necks = Vec::new();
    if hold > 0.02 && look.neck > 0.0 {
        let reach = (half - 20.0).max(0.0);
        let to = from.clamp(v - reach, v + reach);
        necks.push((
            wall.neck((-5.0, from), (near + 12.0, to)),
            [
                17.0 * hold * look.neck,
                24.0 * hold * look.neck,
                (1.0 + 13.0 * hold.powf(1.5)) * look.neck,
                18.0 * hold + 1.0,
            ],
        ));
    }
    let bottom = (whole.y + whole.h) as f32 - 6.0;
    let at = |k: f32| [whole.x as f32 + whole.w as f32 * k, bottom];
    let mut drops = drips(
        look,
        t,
        &[
            (at(0.2), 6.5, 250.0, 360.0),
            (at(0.59), 4.5, 300.0, 300.0),
            (at(0.89), 5.5, 275.0, 340.0),
        ],
    );
    // Порвался: кончик втягивается обратно.
    let tip = (1.0 - step(300.0, 360.0, t)) * step(280.0, 300.0, t);
    if tip > 0.02 && look.neck > 0.0 {
        let [x, y] = wall.point(2.0 * tip, from);
        drops.push([x, y, 5.0 * tip * look.neck, 1.7]);
    }
    let text = step(330.0, 520.0, t);
    Frame {
        bodies: vec![(
            wall.body(near + tall, v, tall, half),
            [mix(40.0, RADIUS, step(0.55, 1.0, q)), t / 60.0],
        )],
        wall: Some((wall, 30.0 * hold)),
        necks,
        drops,
        wobble: 2.6 * (1.0 - step(230.0, 560.0, t)),
        wet: step(0.0, 40.0, t) * (1.0 - step(330.0, 620.0, t)),
        text,
        rest: text,
        ..Frame::default()
    }
    .effect(plates, monitor, look)
}

/// Втекает обратно в стенку у точки `from`: меню, карточка или окно.
pub fn card_away(
    t: f32,
    wall: Wall,
    from: f32,
    plates: &[Rect],
    monitor: Size,
    look: &Look,
) -> Effect {
    let (u0, u1, v0, v1) = wall.local(union(plates));
    let (cv, hv, hu) = ((v0 + v1) / 2.0, (v1 - v0) / 2.0, (u1 - u0) / 2.0);
    let x = (t / CLOSE).clamp(0.0, 1.0);
    let p = 1.0 - step(0.0, 1.0, x.powf(1.5));
    let q = 1.0 - step(0.0, 0.85, x);
    let v = mix(from, cv, q);
    let half = mix(12.0, hv, q).max(4.0);
    let tall = mix(10.0, hu, mix(p, q, 0.35)).max(4.0);
    // К концу — вся за стенкой.
    let near = mix(-2.0 * tall - 6.0, u0, p);
    let hold = step(60.0, 190.0, t) * (1.0 - step(270.0, CLOSE, t));
    let mut necks = Vec::new();
    if hold > 0.02 && look.neck > 0.0 {
        let reach = (half - 20.0).max(0.0);
        necks.push((
            wall.neck(
                (-5.0, from),
                (near + 12.0, from.clamp(v - reach, v + reach)),
            ),
            [
                17.0 * hold * look.neck,
                24.0 * hold * look.neck,
                14.0 * hold * look.neck,
                18.0 * hold + 1.0,
            ],
        ));
    }
    let wet = step(0.0, 120.0, t);
    let text = 1.0 - step(0.0, 110.0, t);
    Frame {
        bodies: vec![(
            wall.body(near + tall, v, tall, half),
            [mix(40.0, RADIUS, step(0.55, 1.0, q)), t / 60.0],
        )],
        wall: Some((wall, 30.0 * hold)),
        necks,
        wobble: 1.5 * wet,
        wet,
        text,
        rest: text,
        ..Frame::default()
    }
    .effect(plates, monitor, look)
}

/// Окно отделяется от соседа: край выпирает, натекает на своё место, три
/// перешейка рвутся один за другим.
pub fn window(t: f32, wall: Wall, plate: Rect, monitor: Size, look: &Look) -> Effect {
    let (u0, u1, v0, v1) = wall.local(plate);
    let (cv, hv) = ((v0 + v1) / 2.0, (v1 - v0) / 2.0);
    let p = spring(t - 50.0, 590.0, look.damping(0.62));
    let q = spring(t - 90.0, 550.0, look.damping(0.7));
    let far = mix(-20.0, u1, p);
    let near = mix(-70.0, u0, step(100.0, 250.0, t)).min(far - 30.0);
    let half = mix(hv.min(60.0), hv, q).max(hv.min(30.0));
    let hold = 1.0 - step(110.0, 250.0, t);
    let mut necks = Vec::new();
    if t > 60.0 && look.neck > 0.0 {
        for (along, w) in [(-0.31, 1.0), (0.08, 1.5), (0.49, 0.8)] {
            let m = 1.0 - step(200.0 + w * 50.0, 290.0 + w * 60.0, t);
            if m > 0.02 {
                let v = cv + along * hv * q;
                let r = 30.0 * m * w * look.neck;
                let waist = 16.0 * m.powf(1.6) * w * look.neck;
                necks.push((
                    wall.neck((-8.0, v), (near + 18.0, v)),
                    [r, r, waist, 26.0 * m],
                ));
            }
        }
    }
    // Капли — в просвете между окнами.
    let gap = |along: f32| wall.point(u0 / 2.0, cv + along * hv);
    let items = [
        (gap(0.19), 6.0, 285.0, 330.0),
        (gap(-0.25), 4.5, 265.0, 300.0),
        (gap(0.54), 4.0, 300.0, 280.0),
    ];
    let text = step(350.0, 560.0, t);
    Frame {
        bodies: vec![(
            wall.body((near + far) / 2.0, cv, (far - near) / 2.0, half),
            [mix(170.0, RADIUS, step(0.35, 1.0, q)), t / 60.0],
        )],
        wall: Some((wall, 70.0 * hold)),
        necks,
        drops: drips(look, t, &items),
        wobble: 5.0 * (1.0 - step(230.0, 580.0, t)),
        wet: step(30.0, 80.0, t) * (1.0 - step(340.0, 640.0, t)),
        text,
        rest: text,
        ..Frame::default()
    }
    .effect(&[plate], monitor, look)
}

/// Капля в середине плашки: лаунчер, окно без соседа.
pub fn drop(t: f32, plates: &[Rect], monitor: Size, look: &Look) -> Effect {
    let whole = union(plates);
    let (hw, hh) = (whole.w as f32 / 2.0, whole.h as f32 / 2.0);
    let p = spring(t, 330.0, look.damping(0.74));
    let q = spring(t - 25.0, 330.0, look.damping(0.8));
    let body = [
        whole.x as f32 + hw,
        whole.y as f32 + hh,
        mix(hw.min(40.0), hw, p),
        mix(hh.min(26.0), hh, q),
    ];
    Frame {
        bodies: vec![(body, [mix(60.0, RADIUS, step(0.4, 1.0, q)), t / 50.0])],
        wobble: 2.4 * (1.0 - step(120.0, 320.0, t)),
        wet: 1.0 - step(180.0, 360.0, t),
        text: step(150.0, 300.0, t),
        rest: step(0.0, 200.0, t),
        ..Frame::default()
    }
    .effect(plates, monitor, look)
}

/// Стягивается в каплю и пропадает.
pub fn drop_away(t: f32, plates: &[Rect], monitor: Size, look: &Look) -> Effect {
    let whole = union(plates);
    let (hw, hh) = (whole.w as f32 / 2.0, whole.h as f32 / 2.0);
    let x = (t / CLOSE).clamp(0.0, 1.0);
    let p = 1.0 - step(0.0, 1.0, x);
    let q = 1.0 - step(0.0, 0.85, x);
    let body = [
        whole.x as f32 + hw,
        whole.y as f32 + hh,
        // До нуля: последний кадр пуст.
        mix(-3.0, hw, p),
        mix(-3.0, hh, q.max(p * 0.2)),
    ];
    let wet = step(0.0, 100.0, t);
    Frame {
        bodies: vec![(body, [mix(60.0, RADIUS, step(0.6, 1.0, q)), t / 50.0])],
        wobble: 1.5 * wet * p,
        wet,
        text: 1.0 - step(0.0, 110.0, t),
        rest: 1.0 - step(80.0, CLOSE, t),
        ..Frame::default()
    }
    .effect(plates, monitor, look)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITOR: Size = Size::new(1920, 1080);

    fn look() -> Look {
        Look {
            bounce: 0.5,
            neck: 1.0,
            drops: 1.0,
            wobble: 1.0,
            line: 0.34,
            fill: [0.0, 0.0, 0.0, 1.0],
            ink: [1.0; 4],
        }
    }

    fn vec4(e: &Effect, name: &str) -> [f32; 4] {
        match e.uniforms.iter().find(|(n, _)| *n == name) {
            Some((_, Uniform::Vec4(v))) => *v,
            other => panic!("{name}: {other:?}"),
        }
    }

    fn float(e: &Effect, name: &str) -> f32 {
        match e.uniforms.iter().find(|(n, _)| *n == name) {
            Some((_, Uniform::Float(v))) => *v,
            other => panic!("{name}: {other:?}"),
        }
    }

    #[test]
    fn walls_face_the_plate() {
        let menu = Rect::new(1500, 46, 300, 200);
        let button = Rect::new(1700, 5, 60, 30);
        let wall = Wall::facing(menu, button).unwrap();
        assert_eq!((wall.side, wall.at), (Side::Top, 35.0));
        // Подменю справа от своего пункта.
        let sub = Wall::facing(
            Rect::new(1800, 100, 100, 200),
            Rect::new(1500, 110, 300, 28),
        );
        assert_eq!(sub.unwrap().side, Side::Left);
        assert_eq!(Wall::facing(button, menu).unwrap().side, Side::Bottom);
        assert_eq!(Wall::facing(menu, menu), None);
        let (wall, gap) = Wall::edge(Rect::new(1500, 900, 300, 60), MONITOR);
        assert_eq!((wall.side, gap), (Side::Bottom, 120));
    }

    /// К концу каждая форма стоит ровно на месте: дальше поверхность рисует
    /// себя сама, и скачка не видно.
    #[test]
    fn shapes_settle_on_their_plates() {
        let plate = Rect::new(980, 52, 924, 1012);
        let settled = |e: Effect| {
            let b = vec4(&e, "body[0]");
            let want = [1442.0, 558.0, 462.0, 506.0];
            for (got, want) in b.iter().zip(want) {
                assert!((got - want).abs() < 1.5, "{b:?}");
            }
            assert_eq!(float(&e, "necks"), 0.0);
            assert_eq!(float(&e, "drops"), 0.0);
            assert!(vec4(&e, "look")[3] > 0.999, "содержимое видно целиком");
        };
        for side in Side::ALL {
            let at = match side {
                Side::Top => 40.0,
                Side::Bottom => 1070.0,
                Side::Left => 964.0,
                Side::Right => 1912.0,
            };
            let wall = Wall { side, at };
            settled(window(WINDOW, wall, plate, MONITOR, &look()));
            settled(card(CARD, wall, 700.0, &[plate], MONITOR, &look()));
            settled(panel(PANEL + 60.0, wall, &[plate], MONITOR, &look()));
        }
        settled(drop(DROP, &[plate], MONITOR, &look()));
    }

    #[test]
    fn closed_shapes_leave_nothing() {
        let plate = Rect::new(1500, 46, 300, 200);
        let wall = Wall {
            side: Side::Top,
            at: 35.0,
        };
        let e = card_away(CLOSE, wall, 1700.0, &[plate], MONITOR, &look());
        let b = vec4(&e, "body[0]");
        assert!(b[1] + b[3] <= 35.0, "вся за стенкой: {b:?}");
        assert!(!e.content);
        let e = drop_away(CLOSE, &[plate], MONITOR, &look());
        assert!(vec4(&e, "body[0]")[2] < 0.0);
    }

    #[test]
    fn nothing_is_drawn_behind_the_wall() {
        let wall = Wall {
            side: Side::Top,
            at: 35.0,
        };
        let plate = Rect::new(1500, 46, 300, 200);
        let e = card(100.0, wall, 1700.0, &[plate], MONITOR, &look());
        assert_eq!(e.area.y, 35);
        assert_eq!(float(&e, "necks"), 1.0);
        let calm = Look {
            neck: 0.0,
            drops: 0.0,
            ..look()
        };
        let e = card(300.0, wall, 1700.0, &[plate], MONITOR, &calm);
        assert_eq!((float(&e, "necks"), float(&e, "drops")), (0.0, 0.0));
    }

    /// Имена чисел у шейдера не меняются от кадра к кадру: ядро собирает
    /// его один раз.
    #[test]
    fn uniforms_are_always_the_same() {
        let plate = Rect::new(100, 100, 400, 300);
        let names = |e: Effect| e.uniforms.iter().map(|(n, _)| *n).collect::<Vec<_>>();
        let wall = Wall {
            side: Side::Left,
            at: 90.0,
        };
        let first = names(drop(0.0, &[plate], MONITOR, &look()));
        assert_eq!(first, names(window(200.0, wall, plate, MONITOR, &look())));
        assert_eq!(
            first,
            names(panel(300.0, wall, &[plate; 6], MONITOR, &look()))
        );
        for name in first {
            let name = name.split('[').next().unwrap();
            assert!(
                include_str!("shape.glsl").contains(&format!(" {name}")),
                "{name}"
            );
        }
        assert_eq!(few(vec![plate; 9]).len(), BODIES);
    }
}
