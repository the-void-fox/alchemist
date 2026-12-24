//! Подсветка выбранного из соседей-виджетов (раздел в списке слева): одна
//! на всех, при смене выбора едет от прежнего к новому — анимация
//! `marker.move`; «ртутью» — вытягивается и перетекает.

use std::time::Duration;

use transmutatio::Tween;
use vello_cpu::kurbo::Rect;

use super::{Ui, up, within};
use crate::{paint::Painter, widgets::select::glide};

/// Черта у левого края подсветки.
const EDGE: f64 = 2.0;

pub(super) struct Marker {
    name: String,
    /// Имя выбранного виджета; `None` — не выбран никакой.
    want: Option<String>,
    /// Чей показан сейчас.
    shown: Option<String>,
    /// Откуда едет, без прокрутки.
    from: Rect,
    at: Tween,
    visible: Tween,
}

impl Marker {
    pub(super) fn moving(&mut self, now: Duration) -> bool {
        self.at.moving(now) | self.visible.moving(now) | (self.want != self.shown)
    }
}

impl Ui {
    /// Подсветить виджет `id`; прежний с тем же именем `name` подсветку
    /// отдаёт. Звать при каждой сборке: переживает [`Ui::rebuild`].
    pub fn mark(&mut self, name: &str, id: Option<&str>) {
        let want = id.map(str::to_owned);
        match self.markers.iter_mut().find(|m| m.name == name) {
            Some(marker) => marker.want = want,
            None => self.markers.push(Marker {
                name: name.into(),
                visible: Tween::new(0.0),
                want,
                shown: None,
                from: Rect::ZERO,
                at: Tween::new(1.0),
            }),
        }
    }

    /// Нарисовать подсветки под виджетами, которых касается `part`.
    pub(super) fn paint_markers(
        &self,
        markers: &mut [Marker],
        painter: &mut Painter,
        now: Duration,
        part: impl Fn(usize) -> bool,
        wrap: impl Fn(&mut Painter, Rect, &mut dyn FnMut(&mut Painter)),
    ) {
        for m in markers {
            let find = |id: &Option<String>| {
                let id = id.as_deref()?;
                self.widgets.iter().position(|w| w.id() == id)
            };
            let laid = |i: usize| self.laid.widgets.get(i).copied().unwrap_or_default();
            let motion = self.theme.motion("marker", "move", &m.name);
            if m.want != m.shown {
                let next = find(&m.want);
                match (find(&m.shown), next) {
                    (Some(old), Some(_)) if m.visible.value(now) > 0.0 => {
                        let t = m.at.value(now);
                        m.from = glide(&self.theme, m.from, laid(old), t);
                        m.at = Tween::new(0.0);
                        m.at.go(1.0, &motion, now);
                    }
                    _ => m.at = Tween::new(1.0),
                }
                match next {
                    // Первый показ — сразу: появляется вместе с окном.
                    Some(_) if m.shown.is_none() && m.visible.value(now) <= 0.0 => {
                        m.visible = Tween::new(1.0);
                    }
                    Some(_) => m.visible.go(1.0, &motion, now),
                    None => m.visible = Tween::new(0.0),
                }
                m.shown.clone_from(&m.want);
            }
            let Some(i) = find(&m.shown).filter(|i| part(*i)) else {
                continue;
            };
            let to = laid(i);
            let dy = (self.widget_scroll.get(i).copied().flatten())
                .map_or(0.0, |s| self.scroll_views[s].1);
            let clip = self.clips.get(i).copied().flatten();
            let rect = up(glide(&self.theme, m.from, to, m.at.value(now)), dy);
            let c = &self.theme.colors;
            let shown = m.visible.value(now).clamp(0.0, 1.0);
            let (fill, edge) = (c.surface.fade(shown), c.accent.fade(shown));
            within(painter, clip, rect, |p| {
                wrap(p, rect, &mut |p| {
                    p.fill(rect, 0.0, fill);
                    let line = Rect::new(rect.x0, rect.y0, rect.x0 + EDGE, rect.y1);
                    p.fill(line, 0.0, edge);
                });
            });
        }
    }
}
