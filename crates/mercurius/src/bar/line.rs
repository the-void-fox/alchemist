//! Линия за плашками панели: тонкая, посередине высоты, через весь экран
//! от края до края; видна в просветах между плашками.
//!
//! Ровная, а пока играет звук — тихой волной (`bar-wave`, `[line] wave`):
//! форму считает [`super::wave`], кадры заводит панель.

use mercurius::{paint::Painter, ui::Backdrop, widget::Cx};
use vello_cpu::kurbo::{BezPath, Rect, Stroke};

const WIDTH: f64 = 1.0;

#[derive(Default)]
pub struct Line {
    #[cfg(feature = "bar-wave")]
    pub wave: std::rc::Rc<std::cell::Cell<super::wave::Form>>,
}

impl Line {
    /// Форма линии в полосе `area`: точно по пикселям, чтобы не двоилась.
    fn path(&self, area: Rect) -> BezPath {
        let y = area.center().y.floor() + WIDTH / 2.0;
        #[cfg(feature = "bar-wave")]
        if let Some(path) = self.wave.get().path(area, y) {
            return path;
        }
        let mut path = BezPath::new();
        path.move_to((area.x0, y));
        path.line_to((area.x1, y));
        path
    }
}

impl Backdrop for Line {
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, area: Rect) {
        let color = cx.theme.colors.line_strong;
        painter.stroke_path(&self.path(area), Stroke::new(WIDTH), color);
    }
}

#[cfg(test)]
mod tests {
    use mercurius::{theme::Theme, ui::Ui};
    use vello_cpu::kurbo::Shape;

    use super::*;

    #[test]
    fn line_runs_edge_to_edge_through_the_middle() {
        let bounds = Line::default()
            .path(Rect::new(0.0, 0.0, 400.0, 40.0))
            .bounding_box();
        assert_eq!((bounds.x0, bounds.x1), (0.0, 400.0));
        assert_eq!((bounds.y0, bounds.y1), (20.5, 20.5));
    }

    #[test]
    fn line_is_the_only_thing_on_an_empty_panel_and_asks_no_frames() {
        let mut ui = Ui::new(Theme::default(), "test")
            .transparent()
            .backdrop(Line::default());
        ui.resize(400.0, 40.0);
        let mut painter = Painter::new();
        painter.begin(400, 40, 1.0);
        ui.paint(&mut painter, std::time::Duration::ZERO);
        let mut buffer = vec![0; 400 * 40 * 4];
        painter.finish(&mut buffer);
        let inked: Vec<usize> = (buffer.chunks_exact(4).enumerate())
            .filter(|(_, px)| px[3] != 0)
            .map(|(i, _)| i / 400)
            .collect();
        assert_eq!(inked, vec![20; 400], "одна строка пикселей, во всю ширину");
        assert!(!ui.animating(std::time::Duration::ZERO));
    }
}
