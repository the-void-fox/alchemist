//! Украшения окон от дополнений (`alchemist_api::Ornament`): рамка и
//! подобное. Перед кадром ядро спрашивает о каждом видном окне и держит
//! готовые буферы, при отрисовке кладёт их прямо над окном: украшение едет,
//! тает и уменьшается вместе с ним.

use std::{collections::HashSet, path::Path, sync::Arc};

use alchemist_api::{Decorated, Insets, Ornament, Picture, Rect, Size, WindowId};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                Kind,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                solid::{SolidColorBuffer, SolidColorRenderElement},
                utils::RescaleRenderElement,
            },
            gles::GlesRenderer,
        },
    },
    reexports::calloop::{Interest, Mode, PostAction, generic::Generic},
    utils::{Logical, Physical, Point, Rectangle, Transform},
};
use tracing::{debug, warn};

use crate::{backend::WindowElement, plugins::Loaded, state::Alchemist, workspace::Cover};

/// Готовая часть украшения. Буфер живёт, пока часть есть, — видеокарта
/// перерисовывает только то, что поменялось.
pub enum Part {
    Solid {
        rect: Rect,
        buffer: SolidColorBuffer,
    },
    Image {
        rect: Rect,
        picture: Arc<Picture>,
        opacity: f32,
        buffer: MemoryRenderBuffer,
    },
}

impl Part {
    fn rect(&self) -> Rect {
        match self {
            Self::Solid { rect, .. } | Self::Image { rect, .. } => *rect,
        }
    }

    /// Новая часть; что можно — из прежней на том же месте в списке.
    fn new(ornament: Ornament, old: Option<Part>) -> Self {
        match ornament {
            Ornament::Solid { rect, color } => {
                let mut buffer = match old {
                    Some(Part::Solid { buffer, .. }) => buffer,
                    _ => SolidColorBuffer::default(),
                };
                let [r, g, b, a] = color.0;
                buffer.update((rect.w.max(0), rect.h.max(0)), [r * a, g * a, b * a, a]);
                Self::Solid { rect, buffer }
            }
            Ornament::Image {
                rect,
                picture,
                opacity,
            } => {
                let buffer = match old {
                    Some(Part::Image {
                        picture: old,
                        buffer,
                        ..
                    }) if Arc::ptr_eq(&old, &picture) => buffer,
                    // Байты RGBA по порядку — это Abgr8888 в записи DRM.
                    _ => MemoryRenderBuffer::from_slice(
                        picture.pixels(),
                        Fourcc::Abgr8888,
                        (i32::from(picture.width()), i32::from(picture.height())),
                        1,
                        Transform::Normal,
                        None,
                    ),
                };
                Self::Image {
                    rect,
                    picture,
                    opacity,
                    buffer,
                }
            }
        }
    }
}

/// Место, которое занимают украшения, от угла окна.
pub fn bounds(parts: &[Part]) -> Option<Rectangle<i32, Logical>> {
    parts
        .iter()
        .map(|p| p.rect())
        .map(|r| Rectangle::new((r.x, r.y).into(), (r.w.max(0), r.h.max(0)).into()))
        .reduce(|a, b| a.merge(b))
}

/// Украшения — в `out`, сверху вниз. `at` — угол окна (его геометрии),
/// `center` и `zoom` — вокруг чего и во сколько раз уменьшено окно.
#[allow(clippy::too_many_arguments)]
pub fn push(
    out: &mut Vec<WindowElement>,
    renderer: &mut GlesRenderer,
    parts: &[Part],
    at: Point<f64, Logical>,
    center: Point<i32, Physical>,
    scale: f64,
    alpha: f64,
    zoom: f64,
) {
    for part in parts.iter().rev() {
        let r = part.rect();
        let loc = (at + Point::from((f64::from(r.x), f64::from(r.y)))).to_physical(scale);
        match part {
            Part::Solid { buffer, .. } => {
                let element = SolidColorRenderElement::from_buffer(
                    buffer,
                    loc.to_i32_round(),
                    scale,
                    alpha as f32,
                    Kind::Unspecified,
                );
                out.push(WindowElement::Line(RescaleRenderElement::from_element(
                    element, center, zoom,
                )));
            }
            Part::Image {
                buffer, opacity, ..
            } => {
                let element = MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    loc,
                    buffer,
                    Some(alpha as f32 * opacity),
                    None,
                    Some((r.w, r.h).into()),
                    Kind::Unspecified,
                );
                match element {
                    Ok(element) => out.push(WindowElement::Picture(
                        RescaleRenderElement::from_element(element, center, zoom),
                    )),
                    Err(e) => warn!("картинка украшения: {e}"),
                }
            }
        }
    }
}

fn at_point(p: Point<f64, Logical>) -> alchemist_api::Point {
    alchemist_api::Point::new(p.x.floor() as i32, p.y.floor() as i32)
}

impl Alchemist {
    /// Спросить у дополнений украшения видных окон на этот кадр.
    pub fn update_decorations(&mut self) {
        let mut old = std::mem::take(&mut self.ornaments);
        self.ornaments_move = false;
        if self.extensions.is_empty() {
            return;
        }
        let now = self.now();
        let cursor = self.seat.get_pointer().map(|p| p.current_location());
        let mut covered = HashSet::new();
        let mut asked: Vec<Decorated> = Vec::new();
        for monitor in self.monitors.iter() {
            let scale = (self.space.outputs())
                .find(|o| o.name() == monitor.name)
                .map_or(1.0, |o| o.current_scale().fractional_scale());
            for ws in std::iter::once(monitor.workspace()).chain(monitor.over()) {
                for window in self.shown_windows(ws) {
                    let Some(id) = Self::window_id(window) else {
                        continue;
                    };
                    if self.workspaces[ws].kind(id).cover == Some(Cover::Fullscreen) {
                        covered.insert(id);
                        continue;
                    }
                    let g = window.geometry().size;
                    let actual = (f64::from(g.w), f64::from(g.h));
                    let (sx, sy) = self.animator.stretch(id, actual, now).unwrap_or((1.0, 1.0));
                    let size = Size::new(
                        (actual.0 * sx).round() as i32,
                        (actual.1 * sy).round() as i32,
                    );
                    if size.w <= 0 || size.h <= 0 {
                        continue;
                    }
                    let pointer = cursor
                        .filter(|p| monitor.area.contains(at_point(*p)))
                        .zip(self.space.element_location(window))
                        .map(|(p, loc)| {
                            let (dx, dy) = self.animator.offset(id, now);
                            let corner = (loc + window.geometry().loc).to_f64();
                            at_point(p - corner - Point::from((dx, dy)))
                        });
                    asked.push(Decorated {
                        info: self.info(id),
                        size,
                        focused: ws == self.active && self.workspaces[ws].focused == Some(id),
                        floating: self.workspaces[ws].is_floating(id),
                        scale,
                        pointer,
                        now,
                    });
                }
            }
        }
        for window in &asked {
            let id = window.info.id;
            let ornaments = self.ext_decorate(window);
            let mut was = old.remove(&id).unwrap_or_default().into_iter();
            let parts: Vec<Part> = (ornaments.into_iter())
                .map(|o| Part::new(o, was.next()))
                .collect();
            if !parts.is_empty() {
                self.ornaments.insert(id, parts);
            }
        }
        self.ornaments_move = (self.extensions.iter()).any(|l| l.extension.decorations_move());
        // Окна уходящего стола ещё едут по экрану: украшения — прежние.
        old.retain(|id, _| self.windows.contains_key(id) && !covered.contains(id));
        for (id, parts) in old {
            self.ornaments.entry(id).or_insert(parts);
        }
    }

    pub fn decoration(&self, id: Option<WindowId>) -> &[Part] {
        id.and_then(|id| self.ornaments.get(&id))
            .map_or(&[], Vec::as_slice)
    }

    /// Отступы украшений могли поменяться: спросить и разложить заново.
    pub fn refresh_insets(&mut self) {
        self.insets = insets_of(&self.extensions);
        self.relayout();
    }

    /// Следить за файлом для дополнения `plugin`, пока оно есть.
    pub fn watch_for(&mut self, plugin: &'static str, generation: u64, path: &Path) {
        let watch = match sal::Watch::file(path) {
            Ok(watch) => watch,
            Err(e) => {
                debug!("{plugin}: не следить за {}: {e}", path.display());
                return;
            }
        };
        let source = Generic::new(watch, Interest::READ, Mode::Level);
        let added = self
            .loop_handle
            .insert_source(source, move |_, watch, state| {
                if !watch.as_ref().changed().unwrap_or(true) {
                    return Ok(PostAction::Continue);
                }
                if state.ext_file_changed(plugin, generation) {
                    Ok(PostAction::Continue)
                } else {
                    Ok(PostAction::Remove)
                }
            });
        if let Err(e) = added {
            warn!("{plugin}: слежка за {} не включилась: {e}", path.display());
        }
    }
}

fn insets_of(extensions: &[Loaded]) -> Insets {
    extensions
        .iter()
        .map(|l| l.extension.insets())
        .fold(Insets::default(), Insets::max)
}
