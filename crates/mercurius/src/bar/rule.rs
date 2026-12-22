//! Черта между группами модулей на плашке: короткая, цвета `line`. В
//! списках модулей она — «|». Видна, только пока с обеих сторон от неё есть
//! что показать; пропадает и появляется вместе с соседями (`cell.size`).

use std::{any::Any, time::Duration};

use accesskit::{Node, Role};
use mercurius::{
    paint::Painter,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
};
use vello_cpu::kurbo::Rect;

const WIDTH: f64 = 1.0;
const HEIGHT: f64 = 12.0;

pub struct Rule {
    id: String,
    /// Половина промежутка между модулями, с каждой стороны.
    pad: f64,
    visible: bool,
}

impl Rule {
    pub fn new(id: &str, pad: f64) -> Self {
        Self {
            id: id.into(),
            pad,
            visible: false,
        }
    }

    /// `false` — всё как было: перерисовывать нечего.
    pub fn show(&mut self, visible: bool) -> bool {
        std::mem::replace(&mut self.visible, visible) != visible
    }

    fn full(&self) -> f64 {
        WIDTH + self.pad * 2.0
    }
}

/// Какие черты видны. `row` — то, что стоит на плашке, слева направо: модуль
/// (`Some`: виден ли он) или черта (`None`). Черта нужна, если до неё есть
/// видимый модуль и сразу за ней, до следующей черты, — тоже: между двумя
/// видимыми группами черта всегда одна, у края плашки её не бывает.
pub fn shown(row: &[Option<bool>]) -> Vec<bool> {
    let mut before = false;
    let mut out = Vec::new();
    for (i, item) in row.iter().enumerate() {
        match item {
            Some(visible) => before |= visible,
            None => {
                let mut after = row[i + 1..].iter().map_while(|item| *item);
                out.push(before && after.any(|visible| visible));
            }
        }
    }
    out
}

impl Widget for Rule {
    fn kind(&self) -> &'static str {
        // Анимация — та же, что у соседей-ячеек: едут вместе.
        "cell"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn grow(&self) -> Grow {
        Grow::Y
    }
    fn smooth_size(&self) -> bool {
        true
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (if self.visible { self.full() } else { 0.0 }, HEIGHT)
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let shown = (rect.width() / self.full()).clamp(0.0, 1.0);
        if shown <= 0.0 {
            return;
        }
        let x = (rect.center().x - WIDTH / 2.0).round();
        let y = (rect.center().y - HEIGHT / 2.0).round();
        let line = Rect::new(x, y, x + WIDTH, y + HEIGHT);
        painter.fill(line, 0.0, cx.theme.colors.line.fade(shown));
    }
    fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
        None
    }
    fn tracks_motion(&self) -> bool {
        false
    }
    fn tracks_hover(&self) -> bool {
        false
    }
    fn animating(&mut self, _: Duration) -> bool {
        false
    }
    fn access(&self, rect: Rect) -> Node {
        // Диктору черта ни к чему.
        let mut node = Node::new(Role::GenericContainer);
        node.set_hidden();
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: Option<bool> = None;
    const YES: Option<bool> = Some(true);
    const NO: Option<bool> = Some(false);

    #[test]
    fn rules_stand_only_between_visible_groups() {
        assert_eq!(shown(&[YES, RULE, YES]), [true]);
        // Слева или справа пусто — черты нет.
        assert_eq!(shown(&[NO, RULE, YES]), [false]);
        assert_eq!(shown(&[YES, RULE, NO, NO]), [false]);
        assert_eq!(shown(&[RULE, YES, RULE]), [false, false]);
        // Средняя группа пуста — между крайними одна черта, а не две.
        assert_eq!(shown(&[YES, RULE, NO, RULE, NO, YES]), [false, true]);
        assert_eq!(shown(&[YES, RULE, YES, RULE, YES]), [true, true]);
        assert_eq!(shown(&[]), Vec::<bool>::new());
    }
}
