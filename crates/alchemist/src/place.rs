//! Место плавающего окна: от какого края свободной части монитора и как
//! далеко, и размер. Место держится за ближайший край: окно в правом нижнем
//! углу останется в нём и на другом мониторе, и когда появится панель.
//!
//! Одни и те же поля — `left`/`right`, `top`/`bottom`, `width`, `height` —
//! пишутся в `[[rules]]` и в память окон (см. memory.rs).

use alchemist_api::{Point, Rect, Size};
use serde::{Deserialize, Serialize};

/// Меньше окно мышью и клавишами не сжимается.
pub const MIN_SIZE: i32 = 32;

/// Отступ от края свободной части монитора.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    /// От левого (верхнего) края.
    Start(i32),
    /// От правого (нижнего) края.
    End(i32),
}

/// Где стоит плавающее окно. Нет отступа — посередине по этой оси. Размер
/// 0 — его выбирает само окно (тоже по каждой оси отдельно).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub x: Option<Anchor>,
    pub y: Option<Anchor>,
    pub size: Size,
}

impl Place {
    /// Левый верхний угол окна размера `size` в `area`. `fit` — окно целиком
    /// на мониторе: место пришло из памяти, правила или с другого монитора.
    /// Мышью окно можно задвинуть за край, и тогда оно там и стоит.
    pub fn resolve(&self, area: Rect, size: Size, fit: bool) -> Point {
        Point::new(
            axis(self.x, area.x, area.w, size.w, fit),
            axis(self.y, area.y, area.h, size.h, fit),
        )
    }

    /// Окно поставили в точку `loc`: место держится за ближайший край.
    pub fn set_loc(&mut self, loc: Point, size: Size, area: Rect) {
        self.x = nearest(loc.x - area.x, size.w, area.w);
        self.y = nearest(loc.y - area.y, size.h, area.h);
    }

    /// Размер не больше `area`: правило или память с большого монитора.
    pub fn fitted(mut self, area: Rect) -> Self {
        if self.size.w > area.w {
            self.size.w = area.w;
        }
        if self.size.h > area.h {
            self.size.h = area.h;
        }
        self
    }

    /// Размер, который просим у окна; `None` — пусть выбирает само.
    pub fn request(&self) -> Option<Size> {
        (self.size.w > 0 || self.size.h > 0).then_some(self.size)
    }

    /// Размер, где он задан, а где нет — какой у окна сейчас.
    pub fn size_or(&self, actual: Size) -> Size {
        Size::new(
            if self.size.w > 0 {
                self.size.w
            } else {
                actual.w
            },
            if self.size.h > 0 {
                self.size.h
            } else {
                actual.h
            },
        )
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

fn axis(anchor: Option<Anchor>, start: i32, len: i32, size: i32, fit: bool) -> i32 {
    let at = match anchor {
        None => (len - size) / 2,
        Some(Anchor::Start(gap)) => gap,
        Some(Anchor::End(gap)) => len - size - gap,
    };
    // Не влезает — к началу: заголовок окна виден.
    let at = if fit { at.min(len - size).max(0) } else { at };
    start + at
}

/// Отступ от ближайшего края; посередине (±1) — без отступа.
fn nearest(offset: i32, size: i32, len: i32) -> Option<Anchor> {
    let end = len - size - offset;
    if (offset - end).abs() <= 2 {
        None
    } else if offset <= end {
        Some(Anchor::Start(offset))
    } else {
        Some(Anchor::End(end))
    }
}

/// Края окна, которые тянут мышью.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
}

/// Место полями, как в конфиге и в памяти. Чего нет — не задано.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Fields {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bottom: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
}

impl Fields {
    pub fn check(&self) -> Result<(), &'static str> {
        if self.left.is_some() && self.right.is_some() {
            return Err("left и right сразу");
        }
        if self.top.is_some() && self.bottom.is_some() {
            return Err("top и bottom сразу");
        }
        if self.width.is_some_and(|w| w <= 0) || self.height.is_some_and(|h| h <= 0) {
            return Err("width и height — больше нуля");
        }
        Ok(())
    }

    /// Поля `other` поверх своих; отступ от одного края отменяет отступ от
    /// противоположного.
    pub fn merge(&mut self, other: &Fields) {
        let pair =
            |a: &mut Option<i32>, b: &mut Option<i32>, new_a: Option<i32>, new_b: Option<i32>| {
                if new_a.is_some() {
                    (*a, *b) = (new_a, None);
                } else if new_b.is_some() {
                    (*a, *b) = (None, new_b);
                }
            };
        pair(&mut self.left, &mut self.right, other.left, other.right);
        pair(&mut self.top, &mut self.bottom, other.top, other.bottom);
        if other.width.is_some() {
            self.width = other.width;
        }
        if other.height.is_some() {
            self.height = other.height;
        }
    }

    pub fn place(&self) -> Place {
        let anchor = |start: Option<i32>, end: Option<i32>| {
            start.map(Anchor::Start).or(end.map(Anchor::End))
        };
        Place {
            x: anchor(self.left, self.right),
            y: anchor(self.top, self.bottom),
            size: Size::new(self.width.unwrap_or(0), self.height.unwrap_or(0)),
        }
    }

    pub fn of(place: &Place) -> Self {
        let split = |anchor: Option<Anchor>| match anchor {
            Some(Anchor::Start(gap)) => (Some(gap), None),
            Some(Anchor::End(gap)) => (None, Some(gap)),
            None => (None, None),
        };
        let (left, right) = split(place.x);
        let (top, bottom) = split(place.y);
        let size = |v: i32| (v > 0).then_some(v);
        Self {
            left,
            right,
            top,
            bottom,
            width: size(place.size.w),
            height: size(place.size.h),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect::new(0, 0, 1000, 600);

    #[test]
    fn anchors_follow_the_nearest_edge() {
        let size = Size::new(200, 100);
        let mut place = Place::default();
        assert_eq!(place.resolve(AREA, size, false), Point::new(400, 250));

        // Правый нижний угол с отступом 16.
        place.set_loc(Point::new(784, 484), size, AREA);
        assert_eq!(place.x, Some(Anchor::End(16)));
        assert_eq!(place.y, Some(Anchor::End(16)));
        // Монитор шире — окно всё так же в углу.
        let wide = Rect::new(0, 0, 2000, 1000);
        assert_eq!(place.resolve(wide, size, false), Point::new(1784, 884));

        place.set_loc(Point::new(10, 251), size, AREA);
        assert_eq!(place.x, Some(Anchor::Start(10)));
        assert_eq!(place.y, None, "посередине по высоте");
    }

    #[test]
    fn fit_keeps_the_window_on_the_monitor() {
        let size = Size::new(200, 100);
        let place = Place {
            x: Some(Anchor::Start(900)),
            y: Some(Anchor::End(-50)),
            size: Size::default(),
        };
        assert_eq!(place.resolve(AREA, size, false), Point::new(900, 550));
        assert_eq!(place.resolve(AREA, size, true), Point::new(800, 500));
        // Шире монитора — к левому краю.
        let huge = Size::new(1200, 100);
        assert_eq!(place.resolve(AREA, huge, true).x, 0);
        let big = Place {
            size: Size::new(1500, 300),
            ..place
        };
        assert_eq!(big.fitted(AREA).size, Size::new(1000, 300));
    }

    #[test]
    fn fields_round_trip_and_merge() {
        let fields = Fields {
            right: Some(16),
            bottom: Some(16),
            width: Some(480),
            ..Fields::default()
        };
        let place = fields.place();
        assert_eq!(place.size, Size::new(480, 0));
        assert_eq!(place.request(), Some(Size::new(480, 0)));
        assert_eq!(Fields::of(&place), fields);

        let mut merged = fields;
        merged.merge(&Fields {
            left: Some(0),
            height: Some(270),
            ..Fields::default()
        });
        assert_eq!((merged.left, merged.right), (Some(0), None));
        assert_eq!(
            (merged.bottom, merged.width, merged.height),
            (Some(16), Some(480), Some(270))
        );
        assert!(merged.check().is_ok());

        let both = Fields {
            left: Some(1),
            right: Some(1),
            ..Fields::default()
        };
        assert!(both.check().is_err());
        let zero = Fields {
            width: Some(0),
            ..Fields::default()
        };
        assert!(zero.check().is_err());
    }

    #[test]
    fn corner_under_the_pointer() {
        let rect = Rect::new(100, 100, 200, 100);
        let edges = Edges::corner(rect, Point::new(120, 190));
        assert!(edges.left && edges.bottom && !edges.right && !edges.top);
    }
}
