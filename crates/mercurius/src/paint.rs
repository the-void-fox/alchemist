//! Рисование: фигуры и текст на процессоре (vello_cpu), прямо в общий с
//! композитором буфер. Координаты — логические, масштаб монитора — внутри.

use parley::{Layout, PositionedLayoutItem};
use vello_cpu::{
    Glyph, Pixmap, PixmapMut, RenderContext, Resources,
    kurbo::{Affine, Rect, RoundedRect, Shape, Stroke},
};

use crate::theme::Rgba;

pub struct Painter {
    ctx: RenderContext,
    resources: Resources,
    scale: f64,
}

impl Painter {
    pub fn new() -> Self {
        Self {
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
        self.ctx.set_transform(Affine::scale(scale));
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

    /// Рисовать только внутри `rect`: длинный текст не залезет к соседям.
    pub fn clipped(&mut self, rect: Rect, draw: impl FnOnce(&mut Self)) {
        self.ctx.push_clip_path(&rect.to_path(0.1));
        draw(self);
        self.ctx.pop_clip();
    }

    /// Мягкая тень под прямоугольником.
    pub fn shadow(&mut self, rect: Rect, radius: f64, blur: f64, color: Rgba) {
        self.ctx.set_paint(color.color());
        self.ctx
            .fill_blurred_rounded_rect(&rect, radius as f32, blur as f32);
    }

    /// Текст, свёрстанный Parley, с левым верхним углом в `x`, `y`.
    pub fn text(&mut self, layout: &Layout<Rgba>, x: f64, y: f64) {
        for line in layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                let style = run.style();
                self.ctx.set_paint(style.brush.color());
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

    pub fn scale(&self) -> f64 {
        self.scale
    }
}

impl Default for Painter {
    fn default() -> Self {
        Self::new()
    }
}
