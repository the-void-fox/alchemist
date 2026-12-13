//! Стрелка мыши для своего вывода на мониторы. Берётся из темы XCursor
//! ($XCURSOR_THEME, $XCURSOR_SIZE); нет темы — встроенная стрелка.
//!
//! Это стрелка «по умолчанию». Программа может поставить свою картинку
//! (поверхность курсора), тогда рисуется она.

use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::{Logical, Point, Transform},
};
use tracing::{debug, warn};
use xcursor::{CursorTheme, parser::parse_xcursor};

pub struct Cursor {
    pub buffer: MemoryRenderBuffer,
    /// Точка картинки, которая и есть «кончик» курсора.
    pub hotspot: Point<i32, Logical>,
}

impl Cursor {
    pub fn load() -> Self {
        let theme = std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".into());
        let size = std::env::var("XCURSOR_SIZE")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(24);
        match from_theme(&theme, size) {
            Ok(cursor) => cursor,
            Err(e) => {
                warn!("курсор из темы «{theme}»: {e}; рисую встроенную стрелку");
                fallback()
            }
        }
    }
}

fn from_theme(name: &str, size: u32) -> Result<Cursor, String> {
    let theme = CursorTheme::load(name);
    let path = ["default", "left_ptr"]
        .iter()
        .find_map(|icon| theme.load_icon(icon))
        .ok_or("в теме нет стрелки default")?;
    let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let images = parse_xcursor(&data).ok_or_else(|| format!("{}: не XCursor", path.display()))?;
    // Ближайший к нужному размер. Анимированные стрелки рисуются первым кадром.
    let image = images
        .iter()
        .min_by_key(|image| image.size.abs_diff(size))
        .ok_or_else(|| format!("{}: пустой файл", path.display()))?;
    debug!("курсор {} ({}px)", path.display(), image.size);
    // В файле XCursor пиксели — ARGB в порядке little-endian, как Argb8888 у DRM.
    let buffer = MemoryRenderBuffer::from_slice(
        &image.pixels_rgba,
        Fourcc::Argb8888,
        (image.width as i32, image.height as i32),
        1,
        Transform::Normal,
        None,
    );
    Ok(Cursor {
        buffer,
        hotspot: (image.xhot as i32, image.yhot as i32).into(),
    })
}

/// Простая стрелка: `#` — контур, `.` — заливка.
const ARROW: &[&str] = &[
    "#",
    "##",
    "#.#",
    "#..#",
    "#...#",
    "#....#",
    "#.....#",
    "#......#",
    "#.......#",
    "#........#",
    "#.........#",
    "#......#####",
    "#...#..#",
    "#..##..#",
    "#.#  #..#",
    "##   #..#",
    "#     #..#",
    "      #..#",
    "       ##",
];

fn fallback() -> Cursor {
    let width = ARROW.iter().map(|row| row.len()).max().unwrap_or(1);
    let height = ARROW.len();
    let mut pixels = vec![0u8; width * height * 4];
    for (y, row) in ARROW.iter().enumerate() {
        for (x, c) in row.bytes().enumerate() {
            // Порядок байтов Argb8888: B, G, R, A.
            let color = match c {
                b'#' => [0, 0, 0, 255],
                b'.' => [255, 255, 255, 255],
                _ => continue,
            };
            let i = (y * width + x) * 4;
            pixels[i..i + 4].copy_from_slice(&color);
        }
    }
    Cursor {
        buffer: MemoryRenderBuffer::from_slice(
            &pixels,
            Fourcc::Argb8888,
            (width as i32, height as i32),
            1,
            Transform::Normal,
            None,
        ),
        hotspot: (0, 0).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_arrow_is_well_formed() {
        assert!(
            ARROW
                .iter()
                .all(|row| row.bytes().all(|c| b"#. ".contains(&c)))
        );
        let cursor = fallback();
        assert_eq!(cursor.hotspot, (0, 0).into());
    }
}
