//! Полоски вкладок, которые просят макеты (`Layout::tab_bars`): ядро
//! рисует их отрезками, по отрезку на окно, и по щелчку отдаёт фокус окну
//! отрезка. Какие окна вкладками и где полоска — решает макет. Здесь же
//! подсказка, куда встанет окно, которое тащат мышью (`Layout::drop_hint`).

use std::collections::HashSet;

use alchemist_api::{Placement, Point, Rect, TabBar, WindowId};
use smithay::utils::{Logical, Point as LogicalPoint};

use crate::state::Alchemist;

/// Полоска над окном-вкладкой.
pub struct Tabs {
    pub workspace: usize,
    /// От левого верхнего угла окна (его геометрии): полоска едет вместе с
    /// ним.
    pub offset: Point,
    /// Отрезки от начала полоски.
    pub segments: Vec<(WindowId, Rect)>,
    /// Полоска на мониторе, когда окно стоит на месте, — для щелчков.
    pub screen: Rect,
}

impl Alchemist {
    /// Полоски стола `ws` после раскладки. `area` — где стол на мониторе.
    pub fn set_tabs(&mut self, ws: usize, area: Rect, bars: Vec<TabBar>, placed: &[Placement]) {
        self.tabs.retain(|_, t| t.workspace != ws);
        for bar in bars {
            // Окно не показано или поверх макета — полоски нет.
            let Some(p) = placed
                .iter()
                .find(|p| p.id == bar.window && p.size.is_some())
            else {
                continue;
            };
            let segments: Vec<(WindowId, Rect)> = bar
                .segments()
                .into_iter()
                .map(|(id, r)| (id, Rect::new(r.x - bar.rect.x, r.y - bar.rect.y, r.w, r.h)))
                .collect();
            for (id, rect) in &segments {
                let [r, g, b, a] = if *id == bar.window {
                    bar.active_color.0
                } else {
                    bar.color.0
                };
                // Smithay смешивает цвет с уже умноженной прозрачностью.
                self.tab_colors
                    .entry(*id)
                    .or_default()
                    .update((rect.w, rect.h), [r * a, g * a, b * a, a]);
            }
            self.tabs.insert(
                bar.window,
                Tabs {
                    workspace: ws,
                    offset: Point::new(bar.rect.x - p.loc.x, bar.rect.y - p.loc.y),
                    segments,
                    screen: Rect::new(
                        area.x + bar.rect.x,
                        area.y + bar.rect.y,
                        bar.rect.w,
                        bar.rect.h,
                    ),
                },
            );
        }
    }

    /// Цвета отрезков — только у окон, которые ещё на полосках.
    pub fn prune_tabs(&mut self) {
        let live: HashSet<WindowId> = self
            .tabs
            .values()
            .flat_map(|t| t.segments.iter().map(|&(id, _)| id))
            .collect();
        self.tab_colors.retain(|id, _| live.contains(id));
    }

    /// Окно, чей отрезок под курсором, — на верхнем столе монитора под ним.
    pub fn tab_at(&self, pos: LogicalPoint<f64, Logical>) -> Option<WindowId> {
        let index = self.monitors.at(pos.x, pos.y)?;
        let ws = self.monitors.get(index)?.top();
        let at = Point::new(pos.x.floor() as i32, pos.y.floor() as i32);
        self.tabs
            .values()
            .filter(|t| t.workspace == ws)
            .find_map(|t| {
                let (x, y) = (at.x - t.screen.x, at.y - t.screen.y);
                if x < 0 || y < 0 || x >= t.screen.w || y >= t.screen.h {
                    return None;
                }
                // Просвет между отрезками — левому.
                t.segments
                    .iter()
                    .find(|(_, r)| x < r.x + r.w + TabBar::SPACING)
                    .map(|&(id, _)| id)
            })
    }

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

    /// Щелчок по отрезку: фокус его окну, макет покажет его вместо прежнего.
    pub fn click_tab(&mut self, id: WindowId) {
        self.focus_owner(id);
        self.focus_window(Some(id));
    }
}
