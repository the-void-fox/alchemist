//! Разбор SVG: usvg приводит файл к путям с заливкой и обводкой.

use anyhow::{Context, Result};
use usvg::tiny_skia_path::PathSegment;
use vello_cpu::kurbo::{Affine, BezPath, Cap, Join, Point, Stroke};

use super::{Shape, Svg};
use crate::theme::Rgba;

impl Svg {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let tree = usvg::Tree::from_data(data, &usvg::Options::default(), &Default::default())
            .context("SVG не разобрать")?;
        let size = tree.size();
        let mut shapes = Vec::new();
        collect(tree.root(), 1.0, &mut shapes);
        Ok(Self {
            size: (f64::from(size.width()), f64::from(size.height())),
            shapes,
            symbolic: false,
        })
    }
}

fn collect(group: &usvg::Group, opacity: f32, out: &mut Vec<Shape>) {
    for node in group.children() {
        match node {
            usvg::Node::Group(g) => collect(g, opacity * g.opacity().get(), out),
            usvg::Node::Path(p) if p.is_visible() => {
                let ts = p.abs_transform();
                let affine = Affine::new([ts.sx, ts.ky, ts.kx, ts.sy, ts.tx, ts.ty].map(f64::from));
                let mut path = BezPath::new();
                let pt =
                    |p: usvg::tiny_skia_path::Point| Point::new(f64::from(p.x), f64::from(p.y));
                for segment in p.data().segments() {
                    match segment {
                        PathSegment::MoveTo(a) => path.move_to(pt(a)),
                        PathSegment::LineTo(a) => path.line_to(pt(a)),
                        PathSegment::QuadTo(a, b) => path.quad_to(pt(a), pt(b)),
                        PathSegment::CubicTo(a, b, c) => path.curve_to(pt(a), pt(b), pt(c)),
                        PathSegment::Close => path.close_path(),
                    }
                }
                let path = affine * path;
                let fill = p.fill().and_then(|f| {
                    let c = paint_color(f.paint())?.fade(f64::from(f.opacity().get() * opacity));
                    Some((c, f.rule() == usvg::FillRule::EvenOdd))
                });
                let stroke = p.stroke().and_then(|s| {
                    let c = paint_color(s.paint())?.fade(f64::from(s.opacity().get() * opacity));
                    // Толщина — с масштабом самого пути.
                    let scale = (ts.sx * ts.sy - ts.kx * ts.ky).abs().sqrt();
                    let stroke = Stroke::new(f64::from(s.width().get() * scale))
                        .with_caps(match s.linecap() {
                            usvg::LineCap::Butt => Cap::Butt,
                            usvg::LineCap::Round => Cap::Round,
                            usvg::LineCap::Square => Cap::Square,
                        })
                        .with_join(match s.linejoin() {
                            usvg::LineJoin::Round => Join::Round,
                            usvg::LineJoin::Bevel => Join::Bevel,
                            _ => Join::Miter,
                        });
                    Some((stroke, c))
                });
                out.push(Shape { path, fill, stroke });
            }
            _ => {}
        }
    }
}

fn paint_color(paint: &usvg::Paint) -> Option<Rgba> {
    let (c, alpha) = match paint {
        usvg::Paint::Color(c) => (*c, 1.0),
        usvg::Paint::LinearGradient(g) => {
            let stop = g.stops().first()?;
            (stop.color(), stop.opacity().get())
        }
        usvg::Paint::RadialGradient(g) => {
            let stop = g.stops().first()?;
            (stop.color(), stop.opacity().get())
        }
        usvg::Paint::Pattern(_) => return None,
    };
    Some(Rgba([
        c.red,
        c.green,
        c.blue,
        (alpha * 255.0).round() as u8,
    ]))
}

#[cfg(test)]
mod tests {
    use vello_cpu::kurbo::Rect;

    use super::*;
    use crate::paint::Painter;

    const CHECK: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16">
        <rect x="1" y="1" width="14" height="14" fill="#2ec27e" fill-opacity="0.5"/>
        <path d="M4 8 L7 11 L12 5" stroke="#000" stroke-width="2" fill="none"
              stroke-linecap="round"/>
    </svg>"##;

    #[test]
    fn parses_fills_and_strokes() {
        let svg = Svg::parse(CHECK.as_bytes()).unwrap();
        assert_eq!(svg.size, (16.0, 16.0));
        assert_eq!(svg.shapes.len(), 2);
        assert_eq!(
            svg.shapes[0].fill,
            Some((Rgba([0x2e, 0xc2, 0x7e, 128]), false))
        );
        let (stroke, _) = svg.shapes[1].stroke.as_ref().unwrap();
        assert_eq!((stroke.width, stroke.start_cap), (2.0, Cap::Round));
    }

    #[test]
    fn paints_tinted() {
        let svg = Svg::parse(CHECK.as_bytes()).unwrap();
        let mut painter = Painter::new();
        painter.begin(32, 32, 2.0);
        svg.paint(
            &mut painter,
            Rect::new(0.0, 0.0, 16.0, 16.0),
            Some(Rgba([255, 0, 0, 255])),
        );
        let mut buffer = vec![0; 32 * 32 * 4];
        painter.finish(&mut buffer);
        // Середина: полупрозрачная заливка, но красная, а не зелёная.
        let px = &buffer[(16 * 32 + 2) * 4..][..4];
        assert!(px[0] > 0 && px[1] == 0, "{px:?}");
    }
}
