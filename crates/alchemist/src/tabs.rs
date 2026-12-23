//! Полоски вкладок, которые просят макеты (`Layout::tab_bars`): ядро
//! рисует их отрезками, по отрезку на окно, и по щелчку отдаёт фокус окну
//! отрезка. Какие окна вкладками и где полоска — решает макет.

use std::collections::HashSet;

use alchemist_api::{Placement, Point, Rect, TabBar, WindowId};
use smithay::{
    backend::renderer::element::{Kind, solid::SolidColorRenderElement},
    desktop::Window,
    utils::{Logical, Point as LogicalPoint},
};

use crate::{backend::WindowElement, state::Alchemist};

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

    /// Щелчок по отрезку: фокус его окну, макет покажет его вместо прежнего.
    pub fn click_tab(&mut self, id: WindowId) {
        self.focus_owner(id);
        self.focus_window(Some(id));
    }

    /// Полоска вкладок над окном `window`, если она у него есть. `loc` — где
    /// рисуется окно (его поверхность), в координатах монитора.
    pub fn push_tabs(
        &self,
        elements: &mut Vec<WindowElement>,
        window: &Window,
        loc: LogicalPoint<f64, Logical>,
        scale: f64,
        alpha: f64,
    ) {
        let Some(tabs) = Alchemist::window_id(window).and_then(|id| self.tabs.get(&id)) else {
            return;
        };
        let start = loc
            + window.geometry().loc.to_f64()
            + LogicalPoint::from((tabs.offset.x as f64, tabs.offset.y as f64));
        for (id, rect) in &tabs.segments {
            let Some(buffer) = self.tab_colors.get(id) else {
                continue;
            };
            let at = start + LogicalPoint::from((rect.x as f64, rect.y as f64));
            elements.push(WindowElement::Solid(SolidColorRenderElement::from_buffer(
                buffer,
                at.to_physical(scale).to_i32_round(),
                scale,
                alpha as f32,
                Kind::Unspecified,
            )));
        }
    }
}
