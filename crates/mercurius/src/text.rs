//! Текст: шрифты системы (fontconfig), вёрстка — Parley.

use parley::{
    FontContext, FontFamily, FontFeatures, FontWeight, Layout, LayoutContext, StyleProperty,
};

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

/// Какие цифры брать у шрифта (свойства OpenType). У Cormorant по
/// умолчанию цифры «старого стиля»: 3, 4, 5, 7 и 9 спускаются под строку —
/// для часов и чисел крупно нужны прописные.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Figures {
    /// Как в шрифте.
    #[default]
    Font,
    /// Прописные (`lnum`): все цифры высотой с заглавную, на одной линии.
    Lining,
    /// Прописные одной ширины (`lnum`, `tnum`): часы не меняют ширину от
    /// минуты к минуте.
    Tabular,
}

impl Figures {
    /// Свойства шрифта в записи CSS (`font-feature-settings`).
    fn features(self) -> Option<&'static str> {
        match self {
            Self::Font => None,
            Self::Lining => Some(r#""lnum""#),
            Self::Tabular => Some(r#""lnum", "tnum""#),
        }
    }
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
    /// Какие цифры.
    pub figures: Figures,
}

impl TextStyle {
    /// Обычный текст.
    pub const BODY: Self = Self {
        face: Face::Sans,
        scale: 1.0,
        weight: 400.0,
        spacing: 0.0,
        upper: false,
        figures: Figures::Font,
    };
    /// Метка над чем-то: мелко, моноширинным, прописными, вразрядку.
    pub const LABEL: Self = Self {
        face: Face::Mono,
        scale: 0.69,
        weight: 400.0,
        spacing: 0.17,
        upper: true,
        figures: Figures::Font,
    };
    /// Метка-ярлык: мелкий моноширинный.
    pub const TAG: Self = Self {
        face: Face::Mono,
        scale: 0.69,
        weight: 400.0,
        spacing: 0.0,
        upper: false,
        figures: Figures::Font,
    };
    /// Моноширинный: числа, часы, команды.
    pub const MONO: Self = Self {
        face: Face::Mono,
        scale: 0.92,
        weight: 400.0,
        spacing: 0.0,
        upper: false,
        figures: Figures::Font,
    };
    /// Заголовок с засечками.
    pub const DISPLAY: Self = Self {
        face: Face::Display,
        scale: 1.6,
        weight: 400.0,
        spacing: -0.01,
        upper: false,
        figures: Figures::Font,
    };
    /// Знак (алхимия и прочее).
    pub const SYMBOL: Self = Self {
        face: Face::Symbols,
        scale: 1.2,
        weight: 400.0,
        spacing: 0.0,
        upper: false,
        figures: Figures::Font,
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

    /// Какие цифры (часы — [`Figures::Tabular`]).
    pub fn figures(mut self, figures: Figures) -> Self {
        self.figures = figures;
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
        if let Some(features) = style.figures.features() {
            builder.push_default(StyleProperty::FontFeatures(FontFeatures::from(features)));
        }
        builder.push_default(StyleProperty::Brush(color));
        let mut layout = builder.build(text);
        layout.break_all_lines(max_width);
        layout
    }
}

impl Fonts {
    /// Есть ли в системе семейство с таким именем (одно, не список как в
    /// CSS).
    pub fn has_family(&mut self, name: &str) -> bool {
        self.font_cx.collection.family_id(name).is_some()
    }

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

/// Где на самом деле краска у свёрстанного текста: границы контуров
/// знаков, от левого верхнего угла вёрстки. Рамка строки (ширина и высота
/// вёрстки) включает межстрочье и пустоту над знаком; чтобы поставить
/// одиночный знак (☿, 🜍) точно по центру круга, нужен его контур. `None` —
/// краски нет (пробелы) или шрифт без контуров.
pub fn ink_bounds(layout: &Layout<Rgba>) -> Option<vello_cpu::kurbo::Rect> {
    use parley::PositionedLayoutItem;
    use skrifa::{
        FontRef, GlyphId, MetadataProvider,
        instance::{LocationRef, Size},
        outline::{DrawSettings, OutlinePen},
    };

    /// Перо, которое ничего не рисует, а запоминает крайние точки.
    struct Bounds {
        min: (f32, f32),
        max: (f32, f32),
    }
    impl Bounds {
        fn add(&mut self, x: f32, y: f32) {
            self.min = (self.min.0.min(x), self.min.1.min(y));
            self.max = (self.max.0.max(x), self.max.1.max(y));
        }
    }
    impl OutlinePen for Bounds {
        fn move_to(&mut self, x: f32, y: f32) {
            self.add(x, y);
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.add(x, y);
        }
        // Опорные точки кривых: рамка чуть шире, зато без расчёта
        // экстремумов — для центровки хватает.
        fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
            self.add(cx, cy);
            self.add(x, y);
        }
        fn curve_to(&mut self, c0x: f32, c0y: f32, c1x: f32, c1y: f32, x: f32, y: f32) {
            self.add(c0x, c0y);
            self.add(c1x, c1y);
            self.add(x, y);
        }
        fn close(&mut self) {}
    }

    let mut out: Option<vello_cpu::kurbo::Rect> = None;
    for line in layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(run) = item else {
                continue;
            };
            let font = run.run().font();
            let size = run.run().font_size();
            let Ok(face) = FontRef::from_index(font.data.data(), font.index) else {
                continue;
            };
            let outlines = face.outline_glyphs();
            for g in run.positioned_glyphs() {
                let Some(glyph) = outlines.get(GlyphId::new(g.id)) else {
                    continue;
                };
                let mut pen = Bounds {
                    min: (f32::MAX, f32::MAX),
                    max: (f32::MIN, f32::MIN),
                };
                let settings = DrawSettings::unhinted(Size::new(size), LocationRef::default());
                if glyph.draw(settings, &mut pen).is_err() || pen.min.0 > pen.max.0 {
                    continue;
                }
                // У контура y растёт вверх от базовой линии, у экрана — вниз.
                let rect = vello_cpu::kurbo::Rect::new(
                    f64::from(g.x + pen.min.0),
                    f64::from(g.y - pen.max.1),
                    f64::from(g.x + pen.max.0),
                    f64::from(g.y - pen.min.1),
                );
                out = Some(out.map_or(rect, |r| r.union(rect)));
            }
        }
    }
    out
}

/// Контуры знаков свёрстанного текста одним путём, в координатах вёрстки
/// (левый верхний угол — 0, 0): чтобы обвести знак тонкой линией, а не
/// залить, — как гравюру.
pub fn glyph_outlines(layout: &Layout<Rgba>) -> vello_cpu::kurbo::BezPath {
    use parley::PositionedLayoutItem;
    use skrifa::{
        FontRef, GlyphId, MetadataProvider,
        instance::{LocationRef, Size},
        outline::{DrawSettings, OutlinePen},
    };
    use vello_cpu::kurbo::BezPath;

    struct Pen<'a> {
        path: &'a mut BezPath,
        x: f64,
        y: f64,
    }
    impl Pen<'_> {
        fn p(&self, x: f32, y: f32) -> (f64, f64) {
            (self.x + f64::from(x), self.y - f64::from(y))
        }
    }
    impl OutlinePen for Pen<'_> {
        fn move_to(&mut self, x: f32, y: f32) {
            let p = self.p(x, y);
            self.path.move_to(p);
        }
        fn line_to(&mut self, x: f32, y: f32) {
            let p = self.p(x, y);
            self.path.line_to(p);
        }
        fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
            let (c, p) = (self.p(cx, cy), self.p(x, y));
            self.path.quad_to(c, p);
        }
        fn curve_to(&mut self, c0x: f32, c0y: f32, c1x: f32, c1y: f32, x: f32, y: f32) {
            let (c0, c1, p) = (self.p(c0x, c0y), self.p(c1x, c1y), self.p(x, y));
            self.path.curve_to(c0, c1, p);
        }
        fn close(&mut self) {
            self.path.close_path();
        }
    }

    let mut path = BezPath::new();
    for line in layout.lines() {
        for item in line.items() {
            let PositionedLayoutItem::GlyphRun(run) = item else {
                continue;
            };
            let font = run.run().font();
            let size = run.run().font_size();
            let Ok(face) = FontRef::from_index(font.data.data(), font.index) else {
                continue;
            };
            let outlines = face.outline_glyphs();
            for g in run.positioned_glyphs() {
                let Some(glyph) = outlines.get(GlyphId::new(g.id)) else {
                    continue;
                };
                let mut pen = Pen {
                    path: &mut path,
                    x: f64::from(g.x),
                    y: f64::from(g.y),
                };
                let settings = DrawSettings::unhinted(Size::new(size), LocationRef::default());
                let _ = glyph.draw(settings, &mut pen);
            }
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn figures_are_valid_css() {
        for (figures, n) in [(Figures::Lining, 1), (Figures::Tabular, 2)] {
            let source = figures.features().unwrap();
            let parsed: Vec<_> = parley::FontFeature::parse_css_list(source)
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(parsed.len(), n, "{source}");
        }
        assert_eq!(Figures::Font.features(), None);
        assert_eq!(TextStyle::DISPLAY.figures, Figures::Font);
    }
}
