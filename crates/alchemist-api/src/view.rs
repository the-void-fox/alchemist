//! Вид: что дополнение рисует на мониторе поверх столов или вместо них —
//! обзор, переключатель окон. Ядро рисует, дополнение только описывает:
//! прямоугольники цвета, окна и столы, уменьшенные в прямоугольник.
//!
//! Ядро спрашивает вид перед каждым кадром монитора
//! (`Extension::view`); пока он меняется сам (анимация), дополнение ставит
//! `animating`, а когда поменяло его по событию — зовёт `Core::redraw`.
//! Пока вид открыт, дополнение может взять себе весь ввод
//! (`Core::grab_input`): клавиши и мышь пойдут в `Extension::grabbed`.

use crate::{Color, Point, Rect, WindowId, WorkspaceId};

/// Что нарисовать на мониторе. Координаты — монитора: его левый верхний
/// угол — 0, 0; в логических пикселях.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// Снизу вверх.
    pub elements: Vec<Element>,
    /// Вид закрывает стол: окна стола не рисуются. Панели остаются.
    pub cover: bool,
    /// Вид меняется сам (анимация): ядру — следующий кадр.
    pub animating: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Element {
    /// Прямоугольник цвета.
    Solid { rect: Rect, color: Color },
    /// Окно, растянутое на `rect` (без теней, которые рисует программа).
    /// Пропорции — забота дополнения: `Core::window_size`.
    Window {
        id: WindowId,
        rect: Rect,
        alpha: f32,
    },
    /// Стол, как его раскладывает макет: место для окон
    /// (`Core::workspace_area`) — в `rect`, тем же масштабом и окна за его
    /// краем. Видно только то, что внутри `clip` (обычно — сам `rect`;
    /// шире — видны и окна за краем стола, как колонки scrolling).
    Workspace {
        id: WorkspaceId,
        rect: Rect,
        clip: Rect,
        alpha: f32,
    },
    /// Обои монитора (слой background), растянутые на `rect`: он — весь
    /// монитор, с местом под панелями. Видно только то, что внутри `clip`.
    /// Обоев нет — ничего: что под ними, решает дополнение.
    Wallpaper { rect: Rect, clip: Rect, alpha: f32 },
}

/// Зажатые модификаторы.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
}

impl Modifiers {
    /// Зажат хоть один.
    pub fn any(self) -> bool {
        self.ctrl || self.alt || self.shift || self.logo
    }

    /// Все из `other` зажаты и здесь.
    pub fn contains(self, other: Modifiers) -> bool {
        (self.ctrl || !other.ctrl)
            && (self.alt || !other.alt)
            && (self.shift || !other.shift)
            && (self.logo || !other.logo)
    }
    /// Хоть один из `other` зажат и здесь.
    pub fn intersects(self, other: Modifiers) -> bool {
        (self.ctrl && other.ctrl)
            || (self.alt && other.alt)
            || (self.shift && other.shift)
            || (self.logo && other.logo)
    }
}

/// Кнопка мыши.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    Left,
    Right,
    Middle,
    /// Другая: код из linux/input-event-codes.h.
    Other(u32),
}

/// Ввод, который взяло дополнение (`Core::grab_input`). Точки — монитора,
/// как в `View`.
#[derive(Clone, Debug, PartialEq)]
pub enum Input<'a> {
    /// Клавиша: имя по xkb в латинской раскладке (`Tab`, `Escape`,
    /// `Alt_L`), нажата или отпущена, и модификаторы после неё.
    Key {
        name: &'a str,
        pressed: bool,
        modifiers: Modifiers,
    },
    /// Курсор сдвинулся.
    Motion { monitor: &'a str, at: Point },
    Button {
        monitor: &'a str,
        at: Point,
        button: Button,
        pressed: bool,
    },
    /// Прокрутка в щелчках колеса; вниз и вправо — больше нуля. Тачпад —
    /// дробными щелчками.
    Scroll {
        monitor: &'a str,
        at: Point,
        x: f64,
        y: f64,
    },
}

/// Прямоугольник `inner` из координат `from` — в координаты `to`, с тем же
/// масштабом: так окно стола попадает в его уменьшенный вид.
pub fn map_rect(inner: Rect, from: Rect, to: Rect) -> Rect {
    let sx = to.w as f64 / from.w.max(1) as f64;
    let sy = to.h as f64 / from.h.max(1) as f64;
    let x = to.x as f64 + (inner.x - from.x) as f64 * sx;
    let y = to.y as f64 + (inner.y - from.y) as f64 * sy;
    let right = to.x as f64 + (inner.x + inner.w - from.x) as f64 * sx;
    let bottom = to.y as f64 + (inner.y + inner.h - from.y) as f64 * sy;
    Rect::new(
        x.round() as i32,
        y.round() as i32,
        (right - x).round() as i32,
        (bottom - y).round() as i32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects_map_into_a_smaller_view() {
        let screen = Rect::new(0, 0, 1000, 500);
        let small = Rect::new(100, 50, 500, 250);
        assert_eq!(
            map_rect(Rect::new(500, 0, 500, 500), screen, small),
            Rect::new(350, 50, 250, 250)
        );
    }

    #[test]
    fn modifiers_contain() {
        let alt = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let alt_shift = Modifiers { shift: true, ..alt };
        assert!(alt_shift.contains(alt));
        assert!(!alt.contains(alt_shift));
        assert!(alt.any() && !Modifiers::default().any());
    }
}
