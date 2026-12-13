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
}
