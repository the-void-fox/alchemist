//! Подсказка, куда встанет окно, которое тащат мышью (`Layout::drop_hint`).

use alchemist_api::{Point, Rect, WindowId};
use smithay::utils::{Logical, Point as LogicalPoint};

use crate::state::Alchemist;

impl Alchemist {
    /// Окно тащат, курсор в `pointer`: спросить макет стола под курсором,
    /// куда оно встанет. Подсказка — только окну, вынутому из макета.
    pub fn update_drop_hint(&mut self, id: WindowId, pointer: LogicalPoint<f64, Logical>) {
        let hint = self.find_drop_hint(id, pointer);
        if let Some((_, rect, color)) = &hint {
            let [r, g, b, a] = color.0;
            self.hint_buffer
                .update((rect.w, rect.h), [r * a, g * a, b * a, a]);
        }
        let hint = hint.map(|(monitor, rect, _)| (monitor, rect));
        if hint != self.drop_hint {
            self.drop_hint = hint;
            self.queue_redraw();
        }
    }

    fn find_drop_hint(
        &mut self,
        id: WindowId,
        pointer: LogicalPoint<f64, Logical>,
    ) -> Option<(String, Rect, alchemist_api::Color)> {
        let from = self.workspace_of(id)?;
        if !self.workspaces[from].is_lifted(id) {
            return None;
        }
        let monitor = self.monitors.get(self.monitors.at(pointer.x, pointer.y)?)?;
        let (name, ws) = (monitor.name.clone(), monitor.top());
        let area = self.workspace_area(ws)?;
        let at = Point::new(pointer.x as i32 - area.x, pointer.y as i32 - area.y);
        let hint = self.with_workspace(ws, |w, env| w.drop_hint(at, env))?;
        let r = hint.rect;
        Some((
            name,
            Rect::new(area.x + r.x, area.y + r.y, r.w, r.h),
            hint.color,
        ))
    }

    /// Окно отпустили — подсказки больше нет.
    pub fn clear_drop_hint(&mut self) {
        if self.drop_hint.take().is_some() {
            self.queue_redraw();
        }
    }
}
