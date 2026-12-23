//! Украшения окон: рамка, ярлык, тень — то, что дополнение рисует вокруг
//! окна. Они стоят в его месте по глубине, едут, тают и растягиваются вместе
//! с ним. Место под них в макете — `Extension::insets`.

use std::{sync::Arc, time::Duration};

use crate::{Color, Point, Rect, Size, WindowInfo};

/// Готовая картинка дополнения. Ядро держит её текстуру, пока дополнение
/// отдаёт тот же `Arc`: не поменялось — отдавайте прежний.
#[derive(Debug, PartialEq, Eq)]
pub struct Picture {
    width: u16,
    height: u16,
    pixels: Vec<u8>,
}

impl Picture {
    /// `pixels` — RGBA по байту, цвет умножен на прозрачность, строки
    /// подряд. `None` — размер не сходится или пустой.
    pub fn new(width: u16, height: u16, pixels: Vec<u8>) -> Option<Self> {
        let len = usize::from(width) * usize::from(height) * 4;
        (len > 0 && pixels.len() == len).then_some(Self {
            width,
            height,
            pixels,
        })
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
}

/// Часть украшения. Координаты — от левого верхнего угла окна (без теней,
/// которые рисует программа), в логических пикселях.
#[derive(Clone, Debug, PartialEq)]
pub enum Ornament {
    Solid {
        rect: Rect,
        color: Color,
    },
    Image {
        rect: Rect,
        picture: Arc<Picture>,
        /// 0 — не видно, 1 — как есть.
        opacity: f32,
    },
}

impl Ornament {
    pub fn rect(&self) -> Rect {
        match self {
            Self::Solid { rect, .. } | Self::Image { rect, .. } => *rect,
        }
    }
}

/// Окно, которое сейчас украшают.
#[derive(Clone, Debug)]
pub struct Decorated {
    pub info: WindowInfo,
    /// Каким его видно сейчас: пока окно меняет размер — промежуточный.
    pub size: Size,
    pub focused: bool,
    pub floating: bool,
    /// Масштаб монитора: во сколько раз картинка больше своего `rect`.
    pub scale: f64,
    /// Где курсор, от угла окна; `None` — на другом мониторе.
    pub pointer: Option<Point>,
    /// Время кадра, по нему украшения движутся.
    pub now: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_checks_its_size() {
        assert!(Picture::new(2, 1, vec![0; 8]).is_some());
        assert!(Picture::new(2, 1, vec![0; 7]).is_none());
        assert!(Picture::new(0, 1, vec![]).is_none());
    }
}
