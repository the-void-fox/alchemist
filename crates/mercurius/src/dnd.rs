//! Перетаскивание: что тащим и его значок у курсора. Виджеты — «фишка» и
//! место, куда бросать, — в `widgets::dnd`.

use parley::Layout;
use vello_cpu::kurbo::Rect;

use crate::{paint::Painter, theme::Rgba, widget::Cx};

/// Типы текста, от самого точного. `UTF8_STRING` — для программ из X11.
pub const TEXT_MIMES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
/// Файлы из файлового менеджера: адреса `file://…` по строке.
pub const URI_LIST: &str = "text/uri-list";

/// Что тащим: одни данные в нескольких типах на выбор принимающему.
#[derive(Clone, Debug, PartialEq)]
pub struct Drag {
    pub mimes: Vec<String>,
    pub data: Vec<u8>,
    /// Подпись на значке у курсора.
    pub label: String,
}

impl Drag {
    pub fn text(text: &str) -> Self {
        Self {
            mimes: TEXT_MIMES.iter().map(|m| m.to_string()).collect(),
            data: text.as_bytes().to_vec(),
            label: text.into(),
        }
    }

    /// Данные в типе `mime`, если такой предлагали.
    pub fn data_as(&self, mime: &str) -> Option<&[u8]> {
        self.mimes
            .iter()
            .any(|m| m == mime)
            .then_some(&self.data[..])
    }
}

fn icon_layout(cx: &mut Cx, drag: &Drag) -> Layout<Rgba> {
    let color = cx.theme.colors.accent_text;
    cx.text(&drag.label, color)
}

pub(crate) fn icon_size(cx: &mut Cx, drag: &Drag) -> (f64, f64) {
    let pad = cx.theme.shape.padding;
    let layout = icon_layout(cx, drag);
    (
        f64::from(layout.width().ceil()) + pad * 4.0,
        f64::from(layout.height().ceil()) + pad * 2.0,
    )
}

/// Значок: подпись в «таблетке» цвета акцента.
pub(crate) fn paint_icon(cx: &mut Cx, painter: &mut Painter, drag: &Drag) {
    let (w, h) = icon_size(cx, drag);
    let pad = cx.theme.shape.padding;
    painter.fill(Rect::new(0.0, 0.0, w, h), h / 2.0, cx.theme.colors.accent);
    let layout = icon_layout(cx, drag);
    painter.text(&layout, pad * 2.0, pad);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_offers_its_data_only_in_its_types() {
        let drag = Drag::text("привет");
        assert_eq!(drag.data_as("text/plain"), Some("привет".as_bytes()));
        assert_eq!(drag.data_as("image/png"), None);
    }
}
