//! Текст: шрифты системы (fontconfig), вёрстка — Parley.

use parley::{FontContext, FontFamily, Layout, LayoutContext, StyleProperty};

use crate::theme::Rgba;

/// Шрифты и место под вёрстку — одни на программу.
pub struct Fonts {
    font_cx: FontContext,
    layout_cx: LayoutContext<Rgba>,
}

impl Fonts {
    pub fn new() -> Self {
        Self {
            font_cx: FontContext::new(),
            layout_cx: LayoutContext::new(),
        }
    }

    /// Свёрстанный текст: семейство как в CSS, размер в логических точках.
    pub fn layout(
        &mut self,
        text: &str,
        family: &str,
        size: f32,
        color: Rgba,
        max_width: Option<f32>,
    ) -> Layout<Rgba> {
        let mut builder = self
            .layout_cx
            .ranged_builder(&mut self.font_cx, text, 1.0, true);
        builder.push_default(StyleProperty::FontFamily(FontFamily::Source(
            family.to_owned().into(),
        )));
        builder.push_default(StyleProperty::FontSize(size));
        builder.push_default(StyleProperty::Brush(color));
        let mut layout = builder.build(text);
        layout.break_all_lines(max_width);
        layout
    }
}

impl Fonts {
    /// Для поля ввода: оно верстает себя само (parley::PlainEditor).
    pub(crate) fn contexts(&mut self) -> (&mut FontContext, &mut LayoutContext<Rgba>) {
        (&mut self.font_cx, &mut self.layout_cx)
    }
}

impl Default for Fonts {
    fn default() -> Self {
        Self::new()
    }
}
