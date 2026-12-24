//! Свои шейдеры дополнений: поверхность появляется или исчезает так, как
//! скажет `Extension::transition`.
//!
//! Перед каждым кадром ядро смотрит, какие слои и меню видны
//! (`update_effects`): новое — спросить дополнения. Ответили — пока ответ
//! есть, вместо поверхности рисуется форма из шейдера, а поверх неё —
//! содержимое, снятое в текстуру и обрезанное той же формой. Исчезнувшее
//! рисуется по последнему снимку. Раскладка, клики и фокус об этом не
//! знают, как и об остальных анимациях.

use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    time::Duration,
};

use alchemist_api::{Effect, Rect, Size, Subject, Transition, Uniform, WindowId};
use anyhow::Result;
use smithay::{
    backend::renderer::{
        element::{
            Kind,
            surface::render_elements_from_surface_tree,
            texture::{TextureBuffer, TextureRenderElement},
        },
        gles::{
            GlesPixelProgram, GlesRenderer, GlesTexProgram, GlesTexture, Uniform as GlUniform,
            UniformName, UniformType,
            element::{PixelShaderElement, TextureShaderElement},
        },
    },
    desktop::{PopupKind, PopupManager, layer_map_for_output, utils::bbox_from_surface_tree},
    output::Output,
    reexports::wayland_server::{Resource, backend::ObjectId, protocol::wl_surface::WlSurface},
    utils::{Logical, Physical, Point, Rectangle, Scale, Transform},
    wayland::{
        compositor::{RectangleKind, SurfaceAttributes, with_states},
        shell::wlr_layer::Layer,
    },
};
use tracing::warn;

use crate::{
    animation::{Motion, Snapshot},
    backend::{WindowElement, render_texture},
    state::Alchemist,
};

/// Соседнее окно — не дальше: между окнами только зазор макета.
const NEIGHBOR_GAP: i32 = 80;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Window(WindowId),
    Surface(ObjectId),
}

/// Где слой или меню на мониторе.
#[derive(Clone, Debug)]
struct Seat {
    monitor: String,
    subject: Subject,
    name: String,
    rect: Rect,
    plates: Vec<Rect>,
    declared: bool,
    source: Option<Rect>,
}

/// Идущий эффект.
struct Live {
    key: Key,
    plugin: &'static str,
    monitor: String,
    transition: Transition,
    /// Сосед, из которого вышло окно.
    from: Option<WindowId>,
    started: Duration,
    slowdown: f64,
    effect: Effect,
    /// Снимок исчезнувшего; `None` — поверхность жива.
    gone: Option<Snapshot>,
    /// Стол закрывшегося окна.
    workspace: Option<usize>,
    /// Текстура для содержимого: одна на весь эффект.
    texture: RefCell<Option<GlesTexture>>,
}

struct Programs {
    shape: GlesPixelProgram,
    content: GlesTexProgram,
}

#[derive(Default)]
pub struct Effects {
    live: Vec<Live>,
    /// Слои и меню, видные в прошлом кадре.
    seen: HashMap<ObjectId, Seat>,
    /// Собранные шейдеры по адресу текста; `None` — не собрался.
    programs: RefCell<HashMap<usize, Option<Programs>>>,
}

impl Effects {
    pub fn active(&self) -> bool {
        !self.live.is_empty()
    }

    fn find(&self, key: &Key) -> Option<&Live> {
        self.live.iter().find(|l| l.key == *key && l.gone.is_none())
    }

    /// Прервать эффект поверхности; сколько он шёл, если это появление.
    fn take_opening(&mut self, key: &Key) -> Option<Duration> {
        let opening = (self.find(key))
            .filter(|l| l.transition.opening)
            .map(|l| l.transition.elapsed);
        self.drop_key(key);
        opening
    }

    fn drop_key(&mut self, key: &Key) {
        self.live.retain(|l| l.key != *key);
    }
}

fn rect(r: Rectangle<i32, Logical>) -> Rect {
    Rect::new(r.loc.x, r.loc.y, r.size.w, r.size.h)
}

fn rectangle(r: Rect) -> Rectangle<i32, Logical> {
    Rectangle::new((r.x, r.y).into(), (r.w, r.h).into())
}

/// Плашки, которые программа назвала непрозрачными. Скруглённую плашку
/// одним прямоугольником не назвать: перекрывающиеся — одна плашка.
fn declared_plates(surface: &WlSurface) -> Vec<Rectangle<i32, Logical>> {
    with_states(surface, |states| {
        let mut cached = states.cached_state.get::<SurfaceAttributes>();
        let region = cached.current().opaque_region.as_ref();
        merge(
            region
                .into_iter()
                .flat_map(|r| &r.rects)
                .filter(|(kind, r)| matches!(kind, RectangleKind::Add) && !r.is_empty())
                .map(|(_, r)| *r),
        )
    })
}

fn merge(rects: impl Iterator<Item = Rectangle<i32, Logical>>) -> Vec<Rectangle<i32, Logical>> {
    let mut out: Vec<Rectangle<i32, Logical>> = Vec::new();
    for mut r in rects {
        // Слитое могло дотянуться до уже отложенных: пока есть с кем.
        while let Some(i) = out.iter().position(|o| o.overlaps(r)) {
            r = r.merge(out.swap_remove(i));
        }
        out.push(r);
    }
    out.sort_by_key(|r| (r.loc.x, r.loc.y));
    out
}

/// Сосед окна `own` среди `others`: рядом и вровень хотя бы на половину
/// стороны. Одинаково близкие — левый, верхний, правый, нижний.
fn neighbor_of(own: Rect, others: &[(WindowId, Rect)]) -> Option<WindowId> {
    let overlap = |a: i32, al: i32, b: i32, bl: i32| (a + al).min(b + bl) - a.max(b);
    let sides = |r: Rect| {
        let along = overlap(own.y, own.h, r.y, r.h) * 2 >= own.h;
        let across = overlap(own.x, own.w, r.x, r.w) * 2 >= own.w;
        [
            (own.x - r.x - r.w, along),
            (own.y - r.y - r.h, across),
            (r.x - own.x - own.w, along),
            (r.y - own.y - own.h, across),
        ]
    };
    (others.iter())
        .flat_map(|(id, r)| {
            (sides(*r).into_iter().enumerate())
                .filter(|(_, (gap, level))| *level && (0..=NEIGHBOR_GAP).contains(gap))
                .map(|(side, (gap, _))| (gap, side, *id))
        })
        .min_by_key(|(gap, side, _)| (*gap, *side))
        .map(|(_, _, id)| id)
}

impl Alchemist {
    /// Перед кадром: новые слои и меню — спросить дополнения, идущие
    /// эффекты — на этот кадр, закончившиеся — убрать.
    pub fn update_effects(&mut self) {
        if self.is_locked() {
            // Под блокировкой ничего из этого не видно.
            self.effects.live.clear();
            return;
        }
        let seen = self.surface_seats();
        let old = std::mem::replace(&mut self.effects.seen, seen);
        let fresh: Vec<(ObjectId, Seat)> = (self.effects.seen.iter())
            .filter(|(id, _)| !old.contains_key(*id))
            .map(|(id, seat)| (id.clone(), seat.clone()))
            .collect();
        for (id, seat) in fresh {
            let motion = self.animator.config.motion("default", None);
            self.begin(Key::Surface(id), seat, true, motion, None, None, None, None);
        }

        let now = self.now();
        let mut live = std::mem::take(&mut self.effects.live);
        live.retain_mut(|l| self.next_frame(l, now));
        // Вопрос дополнению мог завести новые.
        live.append(&mut self.effects.live);
        self.effects.live = live;
    }

    fn next_frame(&mut self, l: &mut Live, now: Duration) -> bool {
        if l.gone.is_none() {
            let seat = match &l.key {
                Key::Surface(id) => self.effects.seen.get(id).cloned(),
                Key::Window(id) => self.window_seat(*id),
            };
            let Some(seat) = seat.filter(|s| s.monitor == l.monitor) else {
                return false;
            };
            l.transition.rect = seat.rect;
            l.transition.plates = seat.plates;
            if l.from.is_none() {
                l.transition.source = seat.source;
            }
        }
        if let Some(from) = l.from {
            // Сосед закрылся — остаётся последнее место.
            l.transition.source = self.visible_rect(from, now).or(l.transition.source);
        }
        l.transition.elapsed = now.saturating_sub(l.started).div_f64(l.slowdown.max(0.01));
        let mut effect = None;
        self.one(l.plugin, |e, _| effect = e.transition(&l.transition));
        match effect {
            Some(effect) => {
                l.effect = effect;
                true
            }
            None => false,
        }
    }

    /// Спросить дополнения о поверхности. `true` — кто-то взялся.
    #[allow(clippy::too_many_arguments)]
    fn begin(
        &mut self,
        key: Key,
        seat: Seat,
        opening: bool,
        motion: Motion,
        from: Option<WindowId>,
        gone: Option<Snapshot>,
        workspace: Option<usize>,
        interrupted: Option<Duration>,
    ) -> bool {
        if motion.length().is_zero() || self.is_locked() {
            return false;
        }
        let Some(area) = self.monitors.by_name(&seat.monitor).map(|m| m.area) else {
            return false;
        };
        let now = self.now();
        let transition = Transition {
            subject: seat.subject,
            name: seat.name,
            opening,
            rect: seat.rect,
            plates: seat.plates,
            declared: seat.declared,
            source: match from {
                Some(id) => self.visible_rect(id, now),
                None => seat.source,
            },
            monitor: Size::new(area.w, area.h),
            interrupted,
            elapsed: Duration::ZERO,
        };
        let answer = self.ask(|e, core| Some((core.calling?, e.transition(&transition)?)));
        let Some((plugin, effect)) = answer else {
            return false;
        };
        self.effects.drop_key(&key);
        self.effects.live.push(Live {
            key,
            plugin,
            monitor: seat.monitor,
            transition,
            from,
            started: now,
            slowdown: motion.slowdown,
            effect,
            gone,
            workspace,
            texture: RefCell::new(None),
        });
        true
    }

    /// Окно показало первую картинку. `true` — появлением занялось
    /// дополнение, своей анимации не нужно.
    pub fn effect_window_opened(&mut self, id: WindowId) -> bool {
        if self.extensions.is_empty() {
            return false;
        }
        let Some(seat) = self.window_seat(id) else {
            return false;
        };
        let motion = self.animator.motion("open", Some(id));
        let from = self.window_neighbor(id);
        self.begin(Key::Window(id), seat, true, motion, from, None, None, None)
    }

    /// Окно закрывается, `snapshot` — его последняя картинка. Не взялся
    /// никто — снимок возвращается.
    pub fn effect_window_closed(
        &mut self,
        id: WindowId,
        snapshot: Snapshot,
        ws: usize,
    ) -> Option<Snapshot> {
        let interrupted = self.effects.take_opening(&Key::Window(id));
        let Some(seat) = self.window_seat(id) else {
            return Some(snapshot);
        };
        let motion = self.animator.motion("close", Some(id));
        let from = self.window_neighbor(id);
        // Снимок отдать обратно можно, только если его не взяли: сначала
        // спросить без него.
        let key = Key::Window(id);
        if !self.begin(key, seat, false, motion, from, None, Some(ws), interrupted) {
            return Some(snapshot);
        }
        if let Some(live) = self.effects.live.last_mut() {
            live.gone = Some(snapshot);
        }
        None
    }

    /// Слой или меню уходит, но картинка ещё есть.
    pub fn effect_surface_gone(&mut self, surface: &WlSurface) {
        let id = surface.id();
        let Some(seat) = self.effects.seen.remove(&id) else {
            return;
        };
        let key = Key::Surface(id);
        let interrupted = self.effects.take_opening(&key);
        if self.extensions.is_empty() {
            return;
        }
        let Some((scale, area)) = self.monitor_scale(&seat.monitor) else {
            return;
        };
        let place = seat.rect;
        let motion = self.animator.config.motion("default", None);
        if !self.begin(key, seat, false, motion, None, None, None, interrupted) {
            return;
        }
        let Some(renderer) = self.backend.as_mut().map(|b| b.renderer()) else {
            return;
        };
        let shot = surface_texture(renderer, surface, place.size(), scale, None, true);
        let live = self.effects.live.last_mut();
        match (shot, live) {
            (Ok(texture), Some(live)) => {
                live.gone = Some(Snapshot {
                    buffer: buffer(renderer, texture),
                    rect: Rectangle::new(
                        (place.x + area.x, place.y + area.y).into(),
                        (place.w, place.h).into(),
                    ),
                });
            }
            (Err(e), _) => {
                warn!("снимок слоя: {e}");
                self.effects.live.pop();
            }
            _ => {}
        }
    }

    fn monitor_scale(&self, name: &str) -> Option<(f64, Rect)> {
        let output = self.space.outputs().find(|o| o.name() == name)?;
        let area = self.monitors.by_name(name)?.area;
        Some((output.current_scale().fractional_scale(), area))
    }

    /// Каким окно видно сейчас, в координатах своего монитора.
    fn visible_rect(&self, id: WindowId, now: Duration) -> Option<Rect> {
        let window = self.windows.get(&id)?;
        let area = self.window_area(id)?;
        let loc = self.space.element_location(window)?;
        let g = window.geometry();
        let (dx, dy) = self.animator.offset(id, now);
        let actual = (f64::from(g.size.w), f64::from(g.size.h));
        let (sx, sy) = self.animator.stretch(id, actual, now).unwrap_or((1.0, 1.0));
        Some(Rect::new(
            loc.x + g.loc.x - area.x + dx.round() as i32,
            loc.y + g.loc.y - area.y + dy.round() as i32,
            (actual.0 * sx).round() as i32,
            (actual.1 * sy).round() as i32,
        ))
    }

    fn window_area(&self, id: WindowId) -> Option<Rect> {
        let ws = self.workspace_of(id)?;
        Some(self.monitors.get(self.monitors.of_workspace(ws)?)?.area)
    }

    fn window_seat(&self, id: WindowId) -> Option<Seat> {
        let ws = self.workspace_of(id)?;
        let monitor = self.monitors.get(self.monitors.of_workspace(ws)?)?;
        let plate = self.visible_rect(id, self.now())?;
        let window = self.windows.get(&id)?;
        let bbox = self.window_picture(id)?;
        let g = window.geometry();
        if g.is_empty() {
            return None;
        }
        Some(Seat {
            monitor: monitor.name.clone(),
            subject: Subject::Window(id),
            name: self.info(id).app_id.unwrap_or_default(),
            rect: Rect::new(
                plate.x + bbox.loc.x - g.loc.x,
                plate.y + bbox.loc.y - g.loc.y,
                bbox.size.w,
                bbox.size.h,
            ),
            // Пока окно меняет размер, картинка у него прежняя.
            plates: vec![Rect::new(plate.x, plate.y, g.size.w, g.size.h)],
            declared: false,
            source: None,
        })
    }

    /// Окно макета, стоящее рядом. У плавающего соседей нет.
    fn window_neighbor(&self, id: WindowId) -> Option<WindowId> {
        let ws = self.workspace_of(id)?;
        if self.workspaces[ws].is_floating(id) {
            return None;
        }
        // Места, где окна встанут, а не где они сейчас едут.
        let settled = |id: WindowId| {
            let window = self.windows.get(&id)?;
            let at = self.space.element_location(window)? + window.geometry().loc;
            let size = (self.animator.placed_size(id))
                .unwrap_or_else(|| window.geometry().size.to_f64().into());
            Some(Rect::new(at.x, at.y, size.0 as i32, size.1 as i32))
        };
        let others: Vec<(WindowId, Rect)> = (self.workspaces[ws].windows.iter())
            .filter(|&&other| other != id && !self.workspaces[ws].is_floating(other))
            .filter_map(|&other| Some((other, settled(other)?)))
            .collect();
        neighbor_of(settled(id)?, &others)
    }

    /// Слои над окнами и меню всех слоёв.
    fn surface_seats(&self) -> HashMap<ObjectId, Seat> {
        let mut seats = HashMap::new();
        if self.extensions.is_empty() {
            return seats;
        }
        for output in self.space.outputs() {
            // Сначала `layers_above`: она сама берёт карту слоёв, а замок у
            // карты один — наоборот было бы ожидание самого себя.
            let above = self.layers_above(output);
            let map = layer_map_for_output(output);
            for layer in map.layers() {
                let Some(at) = map.layer_geometry(layer).map(|g| g.loc) else {
                    continue;
                };
                let root = layer.wl_surface();
                let mut add =
                    |surface: &WlSurface, subject, loc: Point<i32, Logical>, plate, source| {
                        let bbox = bbox_from_surface_tree(surface, loc);
                        if bbox.is_empty() {
                            return;
                        }
                        let mut plates = declared_plates(surface);
                        let declared = !plates.is_empty();
                        for p in &mut plates {
                            p.loc += loc;
                        }
                        if !declared {
                            plates.push(Option::unwrap_or(plate, bbox));
                        }
                        seats.insert(
                            surface.id(),
                            Seat {
                                monitor: output.name(),
                                subject,
                                name: layer.namespace().to_owned(),
                                rect: rect(bbox),
                                plates: plates.into_iter().map(rect).collect(),
                                declared,
                                source,
                            },
                        );
                    };
                if above.contains(&layer.layer()) {
                    add(root, Subject::Layer, at, None, None);
                }
                let popups: Vec<(PopupKind, Point<i32, Logical>)> =
                    PopupManager::popups_for_surface(root).collect();
                // Где у каждого меню начало: якорь вложенного — от него.
                let mut starts = BTreeMap::from([(root.id().protocol_id(), at)]);
                starts.extend(
                    (popups.iter())
                        .map(|(p, offset)| (p.wl_surface().id().protocol_id(), at + *offset)),
                );
                for (popup, offset) in &popups {
                    let g = popup.geometry();
                    let source = match popup {
                        PopupKind::Xdg(xdg) => xdg.get_parent_surface().and_then(|parent| {
                            let start = starts.get(&parent.id().protocol_id())?;
                            let mut anchor = xdg.with_pending_state(|s| s.positioner.anchor_rect);
                            anchor.loc += *start;
                            Some(rect(anchor))
                        }),
                        PopupKind::InputMethod(_) => None,
                    };
                    let plate = Rectangle::new(at + *offset, g.size);
                    let plate = (!g.is_empty()).then_some(plate);
                    add(
                        popup.wl_surface(),
                        Subject::Popup,
                        at + *offset - g.loc,
                        plate,
                        source,
                    );
                }
            }
        }
        seats
    }

    /// Идёт ли появление у слоя или меню.
    fn effect_surface(&self, surface: &WlSurface) -> Option<&Live> {
        // Обычно эффектов нет: не искать.
        if self.effects.live.is_empty() {
            return None;
        }
        self.effects.find(&Key::Surface(surface.id()))
    }

    /// Слои `layers` монитора с их меню, сверху вниз.
    pub fn layer_elements(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
        layers: &[Layer],
    ) -> Vec<WindowElement> {
        let scale = output.current_scale().fractional_scale();
        let map = layer_map_for_output(output);
        let mut elements = Vec::new();
        for &layer in layers {
            // Позже открытый — выше.
            for surface in map.layers_on(layer).rev() {
                let Some(at) = map.layer_geometry(surface).map(|g| g.loc) else {
                    continue;
                };
                let root = surface.wl_surface();
                for (popup, offset) in PopupManager::popups_for_surface(root) {
                    let loc = at + offset - popup.geometry().loc;
                    self.push_surface(&mut elements, renderer, popup.wl_surface(), loc, scale);
                }
                self.push_surface(&mut elements, renderer, root, at, scale);
            }
        }
        elements
    }

    fn push_surface(
        &self,
        elements: &mut Vec<WindowElement>,
        renderer: &mut GlesRenderer,
        surface: &WlSurface,
        loc: Point<i32, Logical>,
        scale: f64,
    ) {
        if let Some(live) = self.effect_surface(surface) {
            let size = live.transition.rect.size();
            return self.push_effect(elements, renderer, live, scale, |renderer, old| {
                surface_texture(renderer, surface, size, scale, old, false)
            });
        }
        let loc = loc.to_physical_precise_round(scale);
        elements.extend(
            render_elements_from_surface_tree(
                renderer,
                surface,
                loc,
                Scale::from(scale),
                1.0,
                Kind::Unspecified,
            )
            .into_iter()
            .map(WindowElement::Layer),
        );
    }

    /// Какой-нибудь слой ещё исчезает.
    #[cfg(feature = "screencopy")]
    pub fn layers_leaving(&self) -> bool {
        (self.effects.live.iter()).any(|l| l.gone.is_some() && matches!(l.key, Key::Surface(_)))
    }

    /// Уходящие слои и меню монитора: поверх остальных слоёв.
    pub fn push_gone_layers(
        &self,
        elements: &mut Vec<WindowElement>,
        renderer: &mut GlesRenderer,
        output: &Output,
    ) {
        let name = output.name();
        let scale = output.current_scale().fractional_scale();
        let gone = (self.effects.live.iter().rev())
            .filter(|l| l.monitor == name && matches!(l.key, Key::Surface(_)));
        for live in gone.filter(|l| l.gone.is_some()) {
            self.push_gone(elements, renderer, live, scale);
        }
    }

    /// Закрывшиеся окна стола `ws`.
    pub fn push_gone_windows(
        &self,
        elements: &mut Vec<WindowElement>,
        renderer: &mut GlesRenderer,
        ws: usize,
        scale: f64,
    ) {
        for live in (self.effects.live.iter()).filter(|l| l.workspace == Some(ws)) {
            self.push_gone(elements, renderer, live, scale);
        }
    }

    fn push_gone(
        &self,
        elements: &mut Vec<WindowElement>,
        renderer: &mut GlesRenderer,
        live: &Live,
        scale: f64,
    ) {
        let Some(snapshot) = &live.gone else { return };
        self.push_drawn(elements, renderer, live, scale, |_| {
            Some(snapshot.buffer.clone())
        });
    }

    /// Окно, которое сейчас появляется эффектом. `false` — обычное.
    pub fn push_effect_window(
        &self,
        elements: &mut Vec<WindowElement>,
        renderer: &mut GlesRenderer,
        id: WindowId,
        scale: f64,
    ) -> bool {
        let Some(live) = self.effects.find(&Key::Window(id)) else {
            return false;
        };
        self.push_effect(elements, renderer, live, scale, |renderer, old| {
            self.window_texture(renderer, id, scale, old, false)
        });
        true
    }

    /// Живая поверхность: содержимое снимается заново каждый кадр.
    fn push_effect(
        &self,
        elements: &mut Vec<WindowElement>,
        renderer: &mut GlesRenderer,
        live: &Live,
        scale: f64,
        shoot: impl FnOnce(&mut GlesRenderer, Option<GlesTexture>) -> Result<GlesTexture>,
    ) {
        self.push_drawn(elements, renderer, live, scale, |renderer| {
            let old = live.texture.borrow_mut().take();
            match shoot(renderer, old) {
                Ok(texture) => {
                    *live.texture.borrow_mut() = Some(texture.clone());
                    Some(buffer(renderer, texture))
                }
                Err(e) => {
                    warn!("содержимое эффекта: {e}");
                    None
                }
            }
        });
    }

    fn push_drawn(
        &self,
        elements: &mut Vec<WindowElement>,
        renderer: &mut GlesRenderer,
        live: &Live,
        scale: f64,
        content: impl FnOnce(&mut GlesRenderer) -> Option<TextureBuffer<GlesTexture>>,
    ) {
        let effect = &live.effect;
        let mut programs = self.effects.programs.borrow_mut();
        let programs = (programs.entry(effect.shader.as_ptr() as usize))
            .or_insert_with(|| compile(renderer, effect));
        let place = live.transition.rect;
        let own = |area: Rect| {
            let mut out: Vec<GlUniform<'static>> = effect
                .uniforms
                .iter()
                .map(|(name, value)| match *value {
                    Uniform::Float(v) => GlUniform::new(*name, v),
                    Uniform::Vec2(v) => GlUniform::new(*name, v),
                    Uniform::Vec4(v) => GlUniform::new(*name, v),
                })
                .collect();
            let area = [area.x as f32, area.y as f32, area.w as f32, area.h as f32];
            out.push(GlUniform::new("al_area", area));
            out.push(GlUniform::new("pixel", scale as f32));
            out
        };
        if (effect.content || programs.is_none())
            && let Some(buffer) = content(renderer)
        {
            let loc: Point<f64, Physical> =
                Point::<f64, Logical>::from((f64::from(place.x), f64::from(place.y)))
                    .to_physical(scale);
            let element = TextureRenderElement::from_texture_buffer(
                loc,
                &buffer,
                None,
                None,
                Some((place.w, place.h).into()),
                Kind::Unspecified,
            );
            elements.push(match programs {
                Some(p) => WindowElement::Masked(TextureShaderElement::new(
                    element,
                    p.content.clone(),
                    own(place),
                )),
                // Шейдер не собрался: поверхность видно, но без эффекта.
                None => WindowElement::Texture(element),
            });
        }
        if let Some(p) = programs
            && effect.area.w > 0
            && effect.area.h > 0
        {
            elements.push(WindowElement::Shape(PixelShaderElement::new(
                p.shape.clone(),
                rectangle(effect.area),
                None,
                1.0,
                own(effect.area),
                Kind::Unspecified,
            )));
        }
    }
}

fn buffer(renderer: &mut GlesRenderer, texture: GlesTexture) -> TextureBuffer<GlesTexture> {
    TextureBuffer::from_texture(renderer, texture, 1, Transform::Normal, None)
}

/// Поверхность слоя или меню со своими подповерхностями — в текстуру.
fn surface_texture(
    renderer: &mut GlesRenderer,
    surface: &WlSurface,
    size: Size,
    scale: f64,
    old: Option<GlesTexture>,
    wait: bool,
) -> Result<GlesTexture> {
    let start = bbox_from_surface_tree(surface, (0, 0)).loc;
    let at = Point::<i32, Logical>::from((-start.x, -start.y)).to_physical_precise_round(scale);
    let elements: Vec<WindowElement> = render_elements_from_surface_tree(
        renderer,
        surface,
        at,
        Scale::from(scale),
        1.0,
        Kind::Unspecified,
    )
    .into_iter()
    .map(WindowElement::Layer)
    .collect();
    render_texture(
        renderer,
        &elements,
        (size.w, size.h).into(),
        scale,
        old,
        wait,
    )
}

const HEAD: &str = "
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
varying vec2 v_coords;
uniform float alpha;
uniform vec4 al_area;
uniform float pixel;
";

const SHAPE_MAIN: &str = "
void main() {
    vec2 p = al_area.xy + v_coords * al_area.zw;
    float d = shape(p);
    float cover = clamp(0.5 - d * pixel, 0.0, 1.0) * alpha;
    vec4 color = paint(p, d);
    color.a *= cover;
    gl_FragColor = vec4(color.rgb * color.a, color.a);
}
";

/// Содержимое поверхности для шейдера дополнения; у формы его нет.
const NO_PICTURE: &str = "
vec4 picture(vec2 p) { return vec4(0.0); }
";

const PICTURE: &str = "
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
vec4 picture(vec2 p) {
    vec2 at = (p - al_area.xy) / al_area.zw;
    if (at.x < 0.0 || at.y < 0.0 || at.x > 1.0 || at.y > 1.0) return vec4(0.0);
    vec4 color = texture2D(tex, at);
#if defined(NO_ALPHA)
    color.a = 1.0;
#endif
    return color;
}
";

const CONTENT_MAIN: &str = "
void main() {
    vec2 p = al_area.xy + v_coords * al_area.zw;
    gl_FragColor = clamp(content(p, shape(p)), 0.0, 1.0) * alpha;
}
";

/// Первая строка у шейдера текстуры: Smithay подставляет свои `#define`.
const CONTENT_HEAD: &str = "#version 100
//_DEFINES_
#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif
";

fn compile(renderer: &mut GlesRenderer, effect: &Effect) -> Option<Programs> {
    let mut names: Vec<UniformName<'static>> = effect
        .uniforms
        .iter()
        .map(|(name, value)| {
            let kind = match value {
                Uniform::Float(_) => UniformType::_1f,
                Uniform::Vec2(_) => UniformType::_2f,
                Uniform::Vec4(_) => UniformType::_4f,
            };
            UniformName::new(*name, kind)
        })
        .collect();
    names.push(UniformName::new("al_area", UniformType::_4f));
    names.push(UniformName::new("pixel", UniformType::_1f));
    let body = effect.shader;
    let shape = renderer
        .compile_custom_pixel_shader(format!("{HEAD}{NO_PICTURE}{body}{SHAPE_MAIN}"), &names);
    let content = renderer.compile_custom_texture_shader(
        format!("{CONTENT_HEAD}{HEAD}{PICTURE}{body}{CONTENT_MAIN}"),
        &names,
    );
    match (shape, content) {
        (Ok(shape), Ok(content)) => Some(Programs { shape, content }),
        (shape, content) => {
            for e in [shape.err(), content.err()].into_iter().flatten() {
                warn!("шейдер дополнения не собрать: {e}");
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounded_plates_are_named_by_a_cross() {
        let r = |x, y, w, h| Rectangle::new((x, y).into(), (w, h).into());
        // Плашка со скруглением 4 — крестом; вторая отдельно.
        let cross = [r(14, 5, 92, 30), r(10, 9, 100, 22), r(300, 5, 50, 30)];
        assert_eq!(
            merge(cross.into_iter()),
            [r(10, 5, 100, 30), r(300, 5, 50, 30)]
        );
        // Третий соединяет два прежних.
        let chain = [r(0, 0, 10, 10), r(18, 0, 10, 10), r(5, 0, 20, 10)];
        assert_eq!(merge(chain.into_iter()), [r(0, 0, 28, 10)]);
    }

    #[test]
    fn neighbor_is_close_and_level() {
        let id = WindowId;
        let own = Rect::new(1000, 50, 900, 1000);
        let left = (id(1), Rect::new(10, 50, 980, 1000));
        let far = (id(2), Rect::new(10, 50, 500, 1000));
        let corner = (id(3), Rect::new(10, 50, 980, 100));
        assert_eq!(neighbor_of(own, &[far, corner]), None);
        assert_eq!(neighbor_of(own, &[far, corner, left]), Some(id(1)));
        // Одинаково близкие: левый раньше нижнего.
        let below = (id(4), Rect::new(1000, 1060, 900, 300));
        assert_eq!(neighbor_of(own, &[below, left]), Some(id(1)));
    }
}
