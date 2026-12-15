//! Текст: шрифты системы (fontconfig), вёрстка — Parley.

use parley::{FontContext, FontFamily, FontWeight, Layout, LayoutContext, StyleProperty};

use crate::theme::{Font, Rgba};

/// Какой из шрифтов темы (`[font]`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Face {
    /// Основной, рубленый: `family`.
    #[default]
    Sans,
    /// Моноширинный: `mono`.
    Mono,
    /// С засечками, для заголовков: `display`.
    Display,
    /// Знаки: `symbols`.
    Symbols,
}

/// Как свёрстать текст. Размер — доля размера шрифта темы: тема крупнее —
/// крупнее всё.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub face: Face,
    pub scale: f32,
    /// Насыщенность: 400 — обычный, 500 — средний, 700 — жирный.
    pub weight: f32,
    /// Разрядка, в долях размера (как em в CSS).
    pub spacing: f32,
    /// Прописными.
    pub upper: bool,
}

impl TextStyle {
    /// Обычный текст.
    pub const BODY: Self = Self {
        face: Face::Sans,
        scale: 1.0,
        weight: 400.0,
        spacing: 0.0,
        upper: false,
    };
    /// Метка над чем-то: мелко, прописными, вразрядку.
    pub const LABEL: Self = Self {
        face: Face::Sans,
        scale: 0.77,
        weight: 500.0,
        spacing: 0.14,
        upper: true,
    };
    /// Метка-ярлык: мелкий моноширинный.
    pub const TAG: Self = Self {
        face: Face::Mono,
        scale: 0.72,
        weight: 400.0,
        spacing: 0.0,
        upper: false,
    };
    /// Моноширинный: числа, часы, команды.
    pub const MONO: Self = Self {
        face: Face::Mono,
        scale: 1.0,
        weight: 400.0,
        spacing: 0.0,
        upper: false,
    };
    /// Заголовок с засечками.
    pub const DISPLAY: Self = Self {
        face: Face::Display,
        scale: 1.6,
        weight: 400.0,
        spacing: -0.01,
        upper: false,
    };
    /// Знак (алхимия и прочее).
    pub const SYMBOL: Self = Self {
        face: Face::Symbols,
        scale: 1.2,
        weight: 400.0,
        spacing: 0.0,
        upper: false,
    };

    pub fn scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Прописными (метки, подписи в углу).
    pub fn upper(mut self) -> Self {
        self.upper = true;
        self
    }

    pub fn weight(mut self, weight: f32) -> Self {
        self.weight = weight;
        self
    }

    /// Семейство из темы.
    pub fn family(self, font: &Font) -> &str {
        match self.face {
            Face::Sans => &font.family,
            Face::Mono => &font.mono,
            Face::Display => &font.display,
            Face::Symbols => &font.symbols,
        }
    }
}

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

    /// Свёрстанный текст в стиле `style` из шрифтов темы `font`.
    pub fn styled(
        &mut self,
        text: &str,
        font: &Font,
        style: TextStyle,
        color: Rgba,
        max_width: Option<f32>,
    ) -> Layout<Rgba> {
        let upper;
        let text = if style.upper {
            upper = text.to_uppercase();
            upper.as_str()
        } else {
            text
        };
        let size = font.size * style.scale;
        let mut builder = self
            .layout_cx
            .ranged_builder(&mut self.font_cx, text, 1.0, true);
        builder.push_default(StyleProperty::FontFamily(FontFamily::Source(
            style.family(font).to_owned().into(),
        )));
        builder.push_default(StyleProperty::FontSize(size));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(style.weight)));
        if style.spacing != 0.0 {
            builder.push_default(StyleProperty::LetterSpacing(style.spacing * size));
        }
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
