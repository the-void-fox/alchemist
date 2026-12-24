//! Рисование: фигуры и текст на процессоре (vello_cpu), прямо в общий с
//! композитором буфер. Координаты — логические, масштаб монитора — внутри.

use std::sync::Arc;

use parley::{Layout, PositionedLayoutItem};
use vello_cpu::{
    Glyph, Image, ImageSource, Pixmap, PixmapMut, RenderContext, Resources,
    kurbo::{Affine, BezPath, Cap, Join, Point, Rect, RoundedRect, Shape, Stroke},
    peniko::{ImageQuality, ImageSampler},
    {RasterizerSettings, TargetInit},
};

use crate::theme::Rgba;

/// Какая часть рисунка сейчас рисуется. Виджет, у которого движется лишь
/// малая доля ([`Widget::moving`](crate::widget::Widget::moving)), смотрит
/// сюда: неподвижное рисуется один раз, а в каждом кадре — только остальное.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pass {
    #[default]
    All,
    /// Всё, кроме движущегося.
    Still,
    /// Только движущееся, поверх готового неподвижного.
    Moving,
}

pub struct Painter {
    pass: Pass,
    ctx: RenderContext,
    resources: Resources,
    scale: f64,
}

impl Painter {
    pub fn new() -> Self {
        Self {
            pass: Pass::All,
            ctx: RenderContext::new(1, 1),
            resources: Resources::new(),
            scale: 1.0,
        }
    }

    /// Новый кадр размером `width`×`height` пикселей буфера.
    pub fn begin(&mut self, width: u16, height: u16, scale: f64) {
        if self.ctx.width() != width || self.ctx.height() != height {
            self.ctx = RenderContext::new(width, height);
        } else {
            self.ctx.reset();
        }
        self.scale = scale;
        self.pass = Pass::All;
        self.ctx.set_transform(Affine::scale(scale));
    }

    /// Новый кадр только для куска буфера: `width`×`height` пикселей с
    /// левым верхним углом в `origin` (пиксели буфера). Рисуют так же, в
    /// логических точках всей поверхности; что вне куска — отсекается.
    pub fn begin_region(&mut self, width: u16, height: u16, scale: f64, origin: (f64, f64)) {
        self.begin(width, height, scale);
        self.ctx
            .set_transform(Affine::translate((-origin.0, -origin.1)) * Affine::scale(scale));
    }

    /// Рисовать только эту часть — до следующего `begin`.
    pub fn only(&mut self, pass: Pass) {
        self.pass = pass;
    }

    pub fn pass(&self) -> Pass {
        self.pass
    }

    /// Какой кусок поверхности (логические точки) сейчас рисуется: весь
    /// кадр или область из [`Painter::begin_region`]. Чтобы не рисовать
    /// то, что всё равно не видно.
    pub fn visible(&self) -> Rect {
        let back = self.ctx.transform().inverse();
        back.transform_rect_bbox(Rect::new(
            0.0,
            0.0,
            f64::from(self.ctx.width()),
            f64::from(self.ctx.height()),
        ))
    }

    pub fn fill(&mut self, rect: Rect, radius: f64, color: Rgba) {
        self.ctx.set_paint(color.color());
        if radius > 0.0 {
            let path = RoundedRect::from_rect(rect, radius).to_path(0.1);
            self.ctx.fill_path(&path);
        } else {
            self.ctx.fill_rect(&rect);
        }
    }

    /// Обводка: рамка фокуса, граница поля.
    pub fn stroke(&mut self, rect: Rect, radius: f64, width: f64, color: Rgba) {
        self.ctx.set_paint(color.color());
        self.ctx.set_stroke(Stroke::new(width));
        let path = RoundedRect::from_rect(rect, radius).to_path(0.1);
        self.ctx.stroke_path(&path);
    }

    /// Ломаная с круглыми концами: галочка, стрелка.
    pub fn polyline(&mut self, points: &[Point], width: f64, color: Rgba) {
        let mut path = BezPath::new();
        for (i, &p) in points.iter().enumerate() {
            if i == 0 {
                path.move_to(p);
            } else {
                path.line_to(p);
            }
        }
        self.ctx.set_paint(color.color());
        self.ctx.set_stroke(
            Stroke::new(width)
                .with_caps(Cap::Round)
                .with_join(Join::Round),
        );
        self.ctx.stroke_path(&path);
    }

    /// Залить готовый путь.
    pub fn fill_path(&mut self, path: &BezPath, color: Rgba) {
        self.fill_path_rule(path, color, false);
    }

    /// Залить путь; `even_odd` — правило «чёт-нечет» (дыры в фигурах SVG).
    pub fn fill_path_rule(&mut self, path: &BezPath, color: Rgba, even_odd: bool) {
        self.ctx.set_paint(color.color());
        if even_odd {
            self.ctx.set_fill_rule(vello_cpu::peniko::Fill::EvenOdd);
        }
        self.ctx.fill_path(path);
        if even_odd {
            self.ctx.set_fill_rule(vello_cpu::peniko::Fill::NonZero);
        }
    }

    /// Обвести готовый путь.
    pub fn stroke_path(&mut self, path: &BezPath, stroke: Stroke, color: Rgba) {
        self.ctx.set_paint(color.color());
        self.ctx.set_stroke(stroke);
        self.ctx.stroke_path(path);
    }

    /// Рисовать только внутри `rect`: длинный текст не залезет к соседям.
    pub fn clipped(&mut self, rect: Rect, draw: impl FnOnce(&mut Self)) {
        self.ctx.push_clip_path(&rect.to_path(0.1));
        draw(self);
        self.ctx.pop_clip();
    }

    /// Всё, что нарисует `draw`, — полупрозрачным, как одна картинка:
    /// появление и исчезновение целой панели.
    pub fn faded(&mut self, opacity: f64, draw: impl FnOnce(&mut Self)) {
        if opacity >= 1.0 {
            draw(self);
            return;
        }
        self.ctx.push_opacity_layer(opacity.max(0.0) as f32);
        draw(self);
        self.ctx.pop_layer();
    }

    /// Всё, что нарисует `draw`, — сдвинутым на `dx`, `dy`.
    pub fn shifted(&mut self, dx: f64, dy: f64, draw: impl FnOnce(&mut Self)) {
        let was = *self.ctx.transform();
        self.ctx.set_transform(was * Affine::translate((dx, dy)));
        draw(self);
        self.ctx.set_transform(was);
    }

    /// Всё, что нарисует `draw`, — повёрнутым на `angle` радиан вокруг
    /// `center`.
    pub fn turned(&mut self, center: Point, angle: f64, draw: impl FnOnce(&mut Self)) {
        let was = *self.ctx.transform();
        self.ctx
            .set_transform(was * Affine::rotate_about(angle, center));
        draw(self);
        self.ctx.set_transform(was);
    }

    /// Рисовать только внутри `path`.
    pub fn clipped_path(&mut self, path: &BezPath, draw: impl FnOnce(&mut Self)) {
        self.ctx.push_clip_path(path);
        draw(self);
        self.ctx.pop_clip();
    }

    /// Картинку — в `rect`, растянув (пропорции — забота вызывающего).
    pub fn image(&mut self, pixmap: &Arc<Pixmap>, rect: Rect, alpha: f32) {
        self.image_with(pixmap, rect, alpha, ImageQuality::Medium);
    }

    /// Как [`Painter::image`], но без сглаживания: картинка кладётся точка в
    /// точку (плитки зерна, узоры) — быстрее.
    pub fn image_sharp(&mut self, pixmap: &Arc<Pixmap>, rect: Rect, alpha: f32) {
        self.image_with(pixmap, rect, alpha, ImageQuality::Low);
    }

    fn image_with(&mut self, pixmap: &Arc<Pixmap>, rect: Rect, alpha: f32, quality: ImageQuality) {
        let (w, h) = (f64::from(pixmap.width()), f64::from(pixmap.height()));
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let image = Image {
            image: ImageSource::Pixmap(pixmap.clone()),
            sampler: ImageSampler {
                quality,
                alpha,
                ..ImageSampler::default()
            },
        };
        self.ctx.set_paint(image);
        self.ctx.set_paint_transform(
            Affine::translate((rect.x0, rect.y0))
                * Affine::scale_non_uniform(rect.width() / w, rect.height() / h),
        );
        self.ctx.fill_rect(&rect);
        self.ctx.reset_paint_transform();
    }

    /// Мягкая тень под прямоугольником.
    pub fn shadow(&mut self, rect: Rect, radius: f64, blur: f64, color: Rgba) {
        self.ctx.set_paint(color.color());
        self.ctx
            .fill_blurred_rounded_rect(&rect, radius as f32, blur as f32);
    }

    /// Текст, свёрстанный Parley, с левым верхним углом в `x`, `y`.
    pub fn text(&mut self, layout: &Layout<Rgba>, x: f64, y: f64) {
        self.text_faded(layout, x, y, 1.0);
    }

    /// Текст прозрачнее: `opacity` = 1 — как свёрстан, 0 — не видно. Смена
    /// текста — старый гаснет, новый проявляется — без слоя прозрачности.
    pub fn text_faded(&mut self, layout: &Layout<Rgba>, x: f64, y: f64, opacity: f64) {
        if opacity <= 0.0 {
            return;
        }
        for line in layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                let style = run.style();
                let brush = if opacity < 1.0 {
                    style.brush.fade(opacity)
                } else {
                    style.brush
                };
                self.ctx.set_paint(brush.color());
                let font = run.run().font();
                let size = run.run().font_size();
                let coords: Vec<i16> = run
                    .run()
                    .normalized_coords()
                    .iter()
                    .map(|c| c.to_bits())
                    .collect();
                let glyphs = run.positioned_glyphs().map(|g| Glyph {
                    id: g.id,
                    x: x as f32 + g.x,
                    y: y as f32 + g.y,
                });
                let _ = self
                    .ctx
                    .glyph_run(&mut self.resources, font)
                    .font_size(size)
                    .normalized_coords(&coords)
                    .hint(true)
                    .fill_glyphs(glyphs);
            }
        }
    }

    /// Нарисовать кадр в `buffer` (RGBA, с учётом прозрачности).
    pub fn finish(&mut self, buffer: &mut [u8]) {
        let (w, h) = (self.ctx.width(), self.ctx.height());
        self.ctx.flush();
        match PixmapMut::new(w, h, buffer) {
            Some(target) => self.ctx.render(target, &mut self.resources),
            None => {
                // Буфер не того размера — рисуем к себе и копируем, сколько влезет.
                let mut pixmap = Pixmap::new(w, h);
                self.ctx.render(&mut pixmap, &mut self.resources);
                let data = pixmap.data_as_u8_slice();
                let n = data.len().min(buffer.len());
                buffer[..n].copy_from_slice(&data[..n]);
            }
        }
    }

    /// Как [`Painter::finish`], но поверх того, что в `buffer` уже есть
    /// (RGBA того же размера).
    pub fn finish_over(&mut self, buffer: &mut [u8]) {
        self.ctx.flush();
        if let Some(target) = PixmapMut::new(self.ctx.width(), self.ctx.height(), buffer) {
            let settings = RasterizerSettings {
                target_init: TargetInit::SrcOver,
                ..RasterizerSettings::default()
            };
            self.ctx.render_with(target, &mut self.resources, settings);
        }
    }

    pub fn scale(&self) -> f64 {
        self.scale
    }
}

impl Default for Painter {
    fn default() -> Self {
        Self::new()
    }
}
