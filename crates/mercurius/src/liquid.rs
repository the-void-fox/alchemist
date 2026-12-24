//! «Ртуть» внутри окна: подсветка перетекает с пункта на пункт, список
//! вытекает из своего поля, новая страница заливает старую. Окна, панель и
//! меню течёт Alchemist (плагин `mercury`) — он не видит, что внутри окна,
//! поэтому здесь своё, в том же плоском виде: заливка и тонкая черта.
//!
//! Здесь — только форма: доля пути `t` от 0 до 1 приходит от анимации темы
//! и у пружины бывает чуть больше 1.

use std::f64::consts::PI;

use vello_cpu::kurbo::{BezPath, Point, Rect, Shape};

use crate::{paint::Painter, theme::Rgba};

/// Насколько передний край обгоняет задний.
const STRETCH: f64 = 2.2;
/// Насколько подсветка худеет на полпути, доля толщины.
const WAIST: f64 = 0.22;
/// Шаг точек по краю страницы, точек экрана.
const STEP: f64 = 16.0;
/// Рябь края страницы.
const RIPPLE: f64 = 10.0;
/// Насколько дальние строки отстают от той, из которой течёт.
const LAG: f64 = 0.55;

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Подсветка на пути из `a` в `b`: передний край бежит вперёд, задний
/// догоняет, посередине она тоньше.
pub fn stretch(a: Rect, b: Rect, t: f64) -> Rect {
    if t <= 0.0 {
        return a;
    }
    // Проскок пружины — всем телом.
    let (ahead, behind) = if t >= 1.0 {
        (t, t)
    } else {
        (1.0 - (1.0 - t).powf(STRETCH), t.powf(STRETCH))
    };
    let edge = |from: f64, to: f64, lead: bool| mix(from, to, if lead { ahead } else { behind });
    let (right, down) = (b.center().x > a.center().x, b.center().y > a.center().y);
    let out = Rect::new(
        edge(a.x0, b.x0, !right),
        edge(a.y0, b.y0, !down),
        edge(a.x1, b.x1, right),
        edge(a.y1, b.y1, down),
    );
    let thin = WAIST * (PI * t.min(1.0)).sin() / 2.0;
    let moved = b.center() - a.center();
    if moved.x.abs() > moved.y.abs() {
        out.inset((0.0, -out.height() * thin))
    } else {
        out.inset((-out.width() * thin / 4.0, 0.0))
    }
}

/// Список, вытекающий из поля.
pub struct Pour {
    /// Сам список.
    pub body: BezPath,
    /// Перешеек от поля к нему, пока не оторвался.
    pub neck: Option<BezPath>,
}

/// Список `list` вытекает из края поля `field`; лежит под ним или над ним.
pub fn pour(field: Rect, list: Rect, radius: f64, t: f64) -> Pour {
    let down = list.center().y >= field.center().y;
    // Считаем вниз от стенки, вверх — зеркально.
    let (wall, near, far) = if down {
        (field.y1, list.y0, list.y1)
    } else {
        (field.y0, list.y1, list.y0)
    };
    let done = t.clamp(0.0, 1.0);
    let wide = 1.0 - (1.0 - done).powi(3);
    let half = mix(list.width() * 0.18, list.width() / 2.0, wide);
    let cx = mix(field.center().x, list.center().x, wide);
    let top = mix(wall, near, done);
    let bottom = mix(wall, far, t.max(0.0));
    let body = Rect::from_points((cx - half, top), (cx + half, bottom));
    // Капля круглая, готовый список — как все плашки.
    let round = (body.width().min(body.height()) / 2.0).min(28.0);
    let r = mix(round, radius, wide).min(round);
    // Перешеек худеет и рвётся на трёх четвертях пути.
    let left = 1.0 - done / 0.75;
    let neck = (left > 0.0 && done > 0.0).then(|| {
        let foot = half * 0.8 * left.sqrt() + 6.0;
        let waist = half * 0.6 * left;
        // Чуть внутрь списка, чтобы не осталось щели.
        let end = top + (bottom - top) * 0.3;
        let mid = (wall + end) / 2.0;
        let mut p = BezPath::new();
        p.move_to((cx - foot, wall));
        p.quad_to((cx - waist, mid), (cx - foot.min(half), end));
        p.line_to((cx + foot.min(half), end));
        p.quad_to((cx + waist, mid), (cx + foot, wall));
        p.close_path();
        p
    });
    Pour {
        body: body.to_rounded_rect(r).to_path(0.1),
        neck,
    }
}

impl Pour {
    /// Плоско: заливка и черта по общему краю, без шва между частями.
    pub fn paint(&self, painter: &mut Painter, fill: Rgba, line: Rgba) {
        let parts = || std::iter::once(&self.body).chain(&self.neck);
        for path in parts() {
            painter.stroke_path(path, vello_cpu::kurbo::Stroke::new(2.0), line);
        }
        for path in parts() {
            painter.fill_path(path, fill);
        }
    }
}

/// Край страницы, заливающей `area` из точки `from` на её левом краю:
/// ближние строки впереди, край рябит, пока течёт. Точки сверху вниз.
pub fn front(area: Rect, from: f64, t: f64) -> Vec<Point> {
    let t = t.clamp(0.0, 1.0);
    let reach = (from - area.y0).abs().max((area.y1 - from).abs()).max(1.0);
    let calm = (PI * t).sin();
    let steps = (area.height() / STEP).ceil().max(1.0) as usize;
    (0..=steps)
        .map(|i| {
            let y = mix(area.y0, area.y1, i as f64 / steps as f64);
            let away = (y - from).abs() / reach;
            let x = (t * (1.0 + LAG) - LAG * away * away).clamp(0.0, 1.0);
            let ripple = (y / 47.0 + t * 7.0).sin() * RIPPLE * calm * x.min(1.0 - x) * 2.0;
            Point::new(area.x0 + area.width() * x + ripple, y)
        })
        .collect()
}

/// Всё, что край `front` уже залил.
pub fn flooded(area: Rect, front: &[Point]) -> BezPath {
    let mut path = BezPath::new();
    path.move_to((area.x0, area.y0));
    for p in front {
        path.line_to(*p);
    }
    path.line_to((area.x0, area.y1));
    path.close_path();
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_starts_and_ends_exactly_in_place() {
        let a = Rect::new(0.0, 0.0, 100.0, 30.0);
        let b = Rect::new(0.0, 90.0, 100.0, 120.0);
        assert_eq!(stretch(a, b, 0.0), a);
        let end = stretch(a, b, 1.0);
        assert!((end.y0 - b.y0).abs() < 1e-9 && (end.x1 - b.x1).abs() < 1e-9);
        // На полпути вытянута и тоньше.
        let half = stretch(a, b, 0.5);
        assert!(half.height() > 60.0, "{half:?}");
        assert!(half.width() < 100.0 && half.width() > 90.0, "{half:?}");
        // И обратно — так же, только вверх.
        let back = stretch(b, a, 0.5);
        assert!((back.height() - half.height()).abs() < 1e-9);
    }

    #[test]
    fn list_pours_out_of_its_field_and_breaks_off() {
        let field = Rect::new(100.0, 100.0, 300.0, 130.0);
        let list = Rect::new(100.0, 136.0, 300.0, 336.0);
        let early = pour(field, list, 2.0, 0.2);
        let b = early.body.bounding_box();
        assert!(b.width() < 180.0 && b.y0 >= 130.0 && b.y1 < 200.0, "{b:?}");
        assert!(early.neck.is_some());
        let end = pour(field, list, 2.0, 1.0);
        assert!(end.neck.is_none(), "оторвался");
        let b = end.body.bounding_box();
        assert!((b.y0 - 136.0).abs() < 0.2 && (b.y1 - 336.0).abs() < 0.2);
        // Места внизу нет — вверх.
        let above = Rect::new(100.0, -106.0, 300.0, 94.0);
        let b = pour(field, above, 2.0, 0.3).body.bounding_box();
        assert!(b.y1 <= 100.0 && b.y0 > 0.0, "{b:?}");
    }

    #[test]
    fn page_floods_from_the_chosen_row() {
        let area = Rect::new(340.0, 0.0, 1600.0, 1000.0);
        let start = front(area, 200.0, 0.0);
        assert!(start.iter().all(|p| (p.x - area.x0).abs() < 1e-6));
        let mid = front(area, 200.0, 0.4);
        let near = |y: f64| {
            mid.iter()
                .min_by(|a, b| (a.y - y).abs().total_cmp(&(b.y - y).abs()))
                .unwrap()
                .x
        };
        assert!(near(200.0) > near(900.0) + 200.0, "ближние строки впереди");
        let end = front(area, 200.0, 1.0);
        assert!(end.iter().all(|p| p.x >= area.x1 - 1e-6), "залито всё");
        let whole = flooded(area, &end).bounding_box();
        assert!(whole.y0 <= area.y0 && whole.y1 >= area.y1);
    }
}
