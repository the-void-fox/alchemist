//! Свои типы геометрии, а не smithay: плагинам не нужен композитор.
//! Координаты — логические пиксели монитора.

use std::str::FromStr;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Size {
    pub w: i32,
    pub h: i32,
}

impl Size {
    pub const fn new(w: i32, h: i32) -> Self {
        Self { w, h }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn from_parts(loc: Point, size: Size) -> Self {
        Self::new(loc.x, loc.y, size.w, size.h)
    }

    pub const fn loc(&self) -> Point {
        Point::new(self.x, self.y)
    }

    pub const fn size(&self) -> Size {
        Size::new(self.w, self.h)
    }

    pub const fn center(&self) -> Point {
        Point::new(self.x + self.w / 2, self.y + self.h / 2)
    }

    /// Точка внутри: левый и верхний край — внутри, правый и нижний — нет.
    pub const fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.x + self.w && p.y < self.y + self.h
    }

    /// Отступ внутрь со всех сторон. Меньше 1×1 прямоугольник не становится.
    pub fn shrink(&self, by: i32) -> Rect {
        Rect::new(
            self.x + by,
            self.y + by,
            (self.w - 2 * by).max(1),
            (self.h - 2 * by).max(1),
        )
    }

    /// Левая (верхняя) часть доли `ratio` и остаток — бок о бок, если
    /// `side_by_side`, иначе одна над другой.
    pub fn split(&self, ratio: f32, side_by_side: bool) -> (Rect, Rect) {
        if side_by_side {
            let first = ((self.w as f32) * ratio).round() as i32;
            (
                Rect::new(self.x, self.y, first, self.h),
                Rect::new(self.x + first, self.y, self.w - first, self.h),
            )
        } else {
            let first = ((self.h as f32) * ratio).round() as i32;
            (
                Rect::new(self.x, self.y, self.w, first),
                Rect::new(self.x, self.y + first, self.w, self.h - first),
            )
        }
    }
}

/// Отступы от краёв окна внутрь: место под украшения.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Insets {
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub left: i32,
}

impl Insets {
    /// Что останется от `r`. Меньше одного пикселя не бывает.
    pub fn shrink(self, r: Rect) -> Rect {
        Rect::new(
            r.x + self.left,
            r.y + self.top,
            (r.w - self.left - self.right).max(1),
            (r.h - self.top - self.bottom).max(1),
        )
    }

    /// Обратно: прямоугольник вместе с отступами.
    pub fn grow(self, r: Rect) -> Rect {
        Rect::new(
            r.x - self.left,
            r.y - self.top,
            r.w + self.left + self.right,
            r.h + self.top + self.bottom,
        )
    }

    /// Отступы, в которые влезут оба.
    pub fn max(self, other: Self) -> Self {
        Self {
            top: self.top.max(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
            left: self.left.max(other.left),
        }
    }
}

/// Края окна, которые тянут мышью.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Edges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

impl Edges {
    /// Ближайший к точке `at` угол окна `rect`.
    pub fn corner(rect: Rect, at: Point) -> Self {
        let left = at.x < rect.x + rect.w / 2;
        let top = at.y < rect.y + rect.h / 2;
        Self {
            left,
            right: !left,
            top,
            bottom: !top,
        }
    }

    /// Края, у которых точка `at` лежит в полосе шириной `band` снаружи
    /// окна `rect`. Пусто — точка не у края (или внутри окна).
    pub fn near(rect: Rect, at: Point, band: i32) -> Self {
        let inside = |v: i32, start: i32, len: i32| v >= start && v < start + len;
        if inside(at.x, rect.x, rect.w) && inside(at.y, rect.y, rect.h) {
            return Self::default();
        }
        let x = inside(at.x, rect.x - band, rect.w + 2 * band);
        let y = inside(at.y, rect.y - band, rect.h + 2 * band);
        if !(x && y) {
            return Self::default();
        }
        Self {
            left: at.x < rect.x,
            right: at.x >= rect.x + rect.w,
            top: at.y < rect.y,
            bottom: at.y >= rect.y + rect.h,
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Прямоугольник `from`, у которого края `self` сдвинули на `delta`;
    /// противоположные стоят на месте.
    pub fn apply(&self, from: Rect, delta: Point) -> Rect {
        let mut r = from;
        if self.left {
            r.x += delta.x;
            r.w -= delta.x;
        } else if self.right {
            r.w += delta.x;
        }
        if self.top {
            r.y += delta.y;
            r.h -= delta.y;
        } else if self.bottom {
            r.h += delta.y;
        }
        r
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    /// Единичный шаг в эту сторону.
    pub const fn delta(self) -> Point {
        match self {
            Direction::Left => Point::new(-1, 0),
            Direction::Right => Point::new(1, 0),
            Direction::Up => Point::new(0, -1),
            Direction::Down => Point::new(0, 1),
        }
    }
}

impl FromStr for Direction {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "left" => Ok(Direction::Left),
            "right" => Ok(Direction::Right),
            "up" => Ok(Direction::Up),
            "down" => Ok(Direction::Down),
            other => Err(format!(
                "«{other}» — не направление: left, right, up или down"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_covers_whole_rect() {
        let r = Rect::new(10, 20, 101, 50);
        let (a, b) = r.split(0.5, true);
        assert_eq!(a.w + b.w, r.w);
        assert_eq!(b.x, a.x + a.w);
        let (a, b) = r.split(0.3, false);
        assert_eq!(a.h + b.h, r.h);
        assert_eq!(b.y, a.y + a.h);
    }

    #[test]
    fn shrink_never_collapses() {
        assert_eq!(Rect::new(0, 0, 10, 10).shrink(20).size(), Size::new(1, 1));
    }

    #[test]
    fn insets_shrink_and_grow_back() {
        let i = Insets {
            top: 6,
            right: 1,
            bottom: 1,
            left: 1,
        };
        let r = Rect::new(10, 20, 300, 200);
        assert_eq!(i.shrink(r), Rect::new(11, 26, 298, 193));
        assert_eq!(i.grow(i.shrink(r)), r);
        assert_eq!(i.shrink(Rect::new(0, 0, 1, 1)).w, 1);
    }
}
