//! Виды дополнений (`alchemist_api::View`): обзор, переключатель окон.
//! Перед кадром ядро спрашивает у дополнений, что рисовать на каждом
//! мониторе, и раскладывает столы, которые попадут в вид; при отрисовке
//! превращает элементы вида в то, что рисует видеокарта: окна и столы —
//! уменьшенными и обрезанными по своему прямоугольнику.
//!
//! Здесь же ввод, который взяло дополнение (`Core::grab_input`).

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use alchemist_api::{Button, Element, Input, Modifiers, Point, Rect, View, WindowId};
use smithay::{
    backend::renderer::{
        element::{
            AsRenderElements, Kind,
            solid::{SolidColorBuffer, SolidColorRenderElement},
            surface::WaylandSurfaceRenderElement,
            utils::{CropRenderElement, RescaleRenderElement},
        },
        gles::GlesRenderer,
    },
    desktop::layer_map_for_output,
    input::pointer::{CursorImageStatus, MotionEvent},
    output::Output,
    utils::{Logical, Physical, Point as LogicalPoint, Rectangle, SERIAL_COUNTER, Scale},
    wayland::shell::wlr_layer::Layer,
};

use crate::{
    backend::WindowElement,
    binds::Mods,
    input::{BTN_LEFT, BTN_RIGHT},
    state::Alchemist,
};

/// Средняя кнопка мыши (linux/input-event-codes.h).
const BTN_MIDDLE: u32 = 0x112;

/// Виды этого кадра и то, что для них приготовлено заранее.
#[derive(Debug, Default)]
pub struct Views {
    /// Вид каждого монитора, где он есть.
    pub shown: HashMap<String, View>,
    /// Где стоят окна столов, которые есть в видах, — как в `Core::window_rects`.
    placements: HashMap<usize, Vec<(WindowId, Rect)>>,
    /// Цвета: монитор и номер элемента. Буфер живёт, пока элемент есть, —
    /// так видеокарта перерисовывает только то, что поменялось.
    buffers: HashMap<(String, usize), SolidColorBuffer>,
}

impl Views {
    /// Вид закрывает стол на мониторе `monitor`.
    pub fn covers(&self, monitor: &str) -> bool {
        self.shown.get(monitor).is_some_and(|v| v.cover)
    }

    pub fn animating(&self) -> bool {
        self.shown.values().any(|v| v.animating)
    }
}

impl From<Mods> for Modifiers {
    fn from(m: Mods) -> Self {
        Modifiers {
            ctrl: m.ctrl,
            alt: m.alt,
            shift: m.shift,
            logo: m.logo,
        }
    }
}

impl Alchemist {
    /// Спросить у дополнений виды на этот кадр. Под блокировкой видов нет.
    pub fn update_views(&mut self) {
        let mut shown = HashMap::new();
        if !self.is_locked() {
            let names: Vec<String> = self.monitors.iter().map(|m| m.name.clone()).collect();
            for name in names {
                if let Some(view) = self.ext_view(&name) {
                    shown.insert(name, view);
                }
            }
        }
        // Столы из видов — разложить; цвета — в буферы.
        let workspaces: HashSet<usize> = shown
            .values()
            .flat_map(|v| &v.elements)
            .filter_map(|e| match e {
                Element::Workspace { id, .. } => Some(id.0),
                _ => None,
            })
            .filter(|ws| *ws < self.workspaces.len())
            .collect();
        // Стол в виде, но не открыт (обзор) — его окнам всё равно нужны
        // размеры из макета: перенесли окно туда — оно сразу станет таким,
        // каким будет на столе.
        let open: HashSet<usize> = self
            .monitors
            .iter()
            .flat_map(|m| std::iter::once(m.workspace()).chain(m.over()))
            .collect();
        for &ws in workspaces.iter().filter(|ws| !open.contains(ws)) {
            self.configure_unshown(ws);
        }
        self.views.placements = workspaces
            .into_iter()
            .map(|ws| (ws, self.window_rects_of(ws)))
            .collect();
        let mut buffers = std::mem::take(&mut self.views.buffers);
        let mut kept = HashMap::new();
        for (name, view) in &shown {
            for (i, element) in view.elements.iter().enumerate() {
                if let Element::Solid { rect, color } = element {
                    let key = (name.clone(), i);
                    let mut buffer = buffers.remove(&key).unwrap_or_default();
                    let [r, g, b, a] = color.0;
                    buffer.update((rect.w.max(0), rect.h.max(0)), [r * a, g * a, b * a, a]);
                    kept.insert(key, buffer);
                }
            }
        }
        self.views.buffers = kept;
        self.views.shown = shown;
    }

    /// Окно видно в виде дополнения — не на самом столе.
    pub fn in_view(&self, id: WindowId) -> bool {
        (self.views.placements.values().flatten()).any(|(w, _)| *w == id)
    }

    /// Где видно окна стола `ws`, в координатах места для окон, снизу вверх:
    /// там, где их ставит макет, а пока едут — в пути. Размер окна, которое
    /// выбирает его само, — его нынешний. Окно, которое тащат (вынутое), —
    /// не здесь: его рисует вид.
    pub fn window_rects_of(&mut self, ws: usize) -> Vec<(WindowId, Rect)> {
        let placements = self.with_workspace(ws, |w, env| w.arrange(env));
        let now = self.now();
        // Окна открытых столов ставит `relayout`, а за остальными, пока их
        // видно только в виде, следим здесь: макет сдвинул — пусть едут.
        let open = (self.monitors.iter()).any(|m| m.workspace() == ws || m.over() == Some(ws));
        if !open && let Some(area) = self.workspace_area(ws) {
            for p in &placements {
                let to = (f64::from(area.x + p.loc.x), f64::from(area.y + p.loc.y));
                let size = p.size.map(|s| (f64::from(s.w), f64::from(s.h)));
                self.animator.place(p.id, to, size, self.in_view(p.id), now);
            }
        }
        placements
            .into_iter()
            .filter(|p| !self.workspaces[ws].is_lifted(p.id))
            .filter_map(|p| {
                let size = p.size.or_else(|| {
                    let g = self.windows.get(&p.id)?.geometry();
                    Some(alchemist_api::Size::new(g.size.w, g.size.h))
                })?;
                Some((p.id, self.shifted(p.id, Rect::from_parts(p.loc, size), now)))
            })
            .collect()
    }

    /// `rect` окна `id` (или то, что едет с ним) — там, где его видно сейчас.
    pub fn shifted(&self, id: WindowId, rect: Rect, now: Duration) -> Rect {
        let (dx, dy) = self.animator.offset(id, now);
        let (dx, dy) = (dx.round() as i32, dy.round() as i32);
        Rect::new(rect.x + dx, rect.y + dy, rect.w, rect.h)
    }

    /// Отправить окнам неоткрытого стола размеры из его макета, не ставя их
    /// на экран.
    fn configure_unshown(&mut self, ws: usize) {
        let placements = self.with_workspace(ws, |w, env| w.arrange(env));
        for p in &placements {
            let Some(window) = self.windows.get(&p.id) else {
                continue;
            };
            let workspace = &self.workspaces[ws];
            let (cover, request) = (workspace.kind(p.id).cover, workspace.request(p.id));
            crate::state::configure(window, p, request, false, cover);
        }
    }

    /// Окна, которые видны в виде монитора: им тоже нужны кадры.
    pub fn view_windows(&self, monitor: &str) -> Vec<WindowId> {
        let Some(view) = self.views.shown.get(monitor) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for element in &view.elements {
            match element {
                Element::Window { id, .. } => out.push(*id),
                Element::Workspace { id, .. } => out.extend(
                    self.views
                        .placements
                        .get(&id.0)
                        .into_iter()
                        .flatten()
                        .map(|(id, _)| *id),
                ),
                Element::Solid { .. } | Element::Wallpaper { .. } => {}
            }
        }
        out
    }

    /// Вид монитора `output` для отрисовки, сверху вниз, в координатах
    /// монитора.
    pub fn view_elements(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
        view: &View,
    ) -> Vec<WindowElement> {
        let name = output.name();
        let scale = output.current_scale().fractional_scale();
        let origin = self.monitors.by_name(&name).map(|m| m.area.loc());
        let mut out = Vec::new();
        for (i, element) in view.elements.iter().enumerate().rev() {
            match element {
                Element::Solid { rect, .. } => {
                    if let Some(buffer) = self.views.buffers.get(&(name.clone(), i)) {
                        let at = logical(rect.loc()).to_physical(scale).to_i32_round();
                        out.push(WindowElement::Solid(SolidColorRenderElement::from_buffer(
                            buffer,
                            at,
                            scale,
                            1.0,
                            Kind::Unspecified,
                        )));
                    }
                }
                Element::Window { id, rect, alpha } => {
                    let Some(window) = self.windows.get(id) else {
                        continue;
                    };
                    let g = window.geometry();
                    if g.size.w <= 0 || g.size.h <= 0 {
                        continue;
                    }
                    let zoom = (
                        rect.w as f64 / g.size.w as f64,
                        rect.h as f64 / g.size.h as f64,
                    );
                    let at = Point::new(rect.x - g.loc.x, rect.y - g.loc.y);
                    push_scaled(
                        &mut out,
                        renderer,
                        window,
                        at,
                        rect.loc(),
                        *rect,
                        zoom,
                        *alpha,
                        scale,
                    );
                }
                Element::Wallpaper { rect, clip, alpha } => {
                    let Some(monitor) = self.monitors.by_name(&name).map(|m| m.area) else {
                        continue;
                    };
                    if monitor.w <= 0 || monitor.h <= 0 {
                        continue;
                    }
                    let zoom = (
                        rect.w as f64 / monitor.w as f64,
                        rect.h as f64 / monitor.h as f64,
                    );
                    let map = layer_map_for_output(output);
                    // Позже открытые — выше.
                    for surface in map.layers_on(Layer::Background).rev() {
                        let Some(g) = map.layer_geometry(surface) else {
                            continue;
                        };
                        push_scaled(
                            &mut out,
                            renderer,
                            surface,
                            Point::new(rect.x + g.loc.x, rect.y + g.loc.y),
                            rect.loc(),
                            *clip,
                            zoom,
                            *alpha,
                            scale,
                        );
                    }
                }
                Element::Workspace {
                    id,
                    rect,
                    clip,
                    alpha,
                } => {
                    let (Some(area), Some(origin), Some(placed)) = (
                        self.workspace_area(id.0),
                        origin,
                        self.views.placements.get(&id.0),
                    ) else {
                        continue;
                    };
                    if area.w <= 0 || area.h <= 0 {
                        continue;
                    }
                    // Место для окон — в координатах монитора.
                    let area = Rect::new(area.x - origin.x, area.y - origin.y, area.w, area.h);
                    let zoom = (rect.w as f64 / area.w as f64, rect.h as f64 / area.h as f64);
                    // Сверху вниз: последнее в раскладке — выше.
                    for (wid, placed) in placed.iter().rev() {
                        let Some(window) = self.windows.get(wid) else {
                            continue;
                        };
                        let g = window.geometry();
                        // Где окно стояло бы на столе в натуральную величину,
                        // если бы стол начинался в углу `rect`.
                        let at =
                            Point::new(rect.x + placed.x - g.loc.x, rect.y + placed.y - g.loc.y);
                        push_scaled(
                            &mut out,
                            renderer,
                            window,
                            at,
                            rect.loc(),
                            *clip,
                            zoom,
                            *alpha,
                            scale,
                        );
                    }
                }
            }
        }
        out
    }

    // ── Ввод, взятый дополнением ────────────────────────────────────────

    /// Кто держит ввод сейчас. Под блокировкой — никто: ввод у неё.
    pub fn input_grab(&self) -> Option<&'static str> {
        self.grab.filter(|_| !self.is_locked())
    }

    /// Ввод — дополнению `plugin`: окна теряют клавиатуру и мышь.
    pub fn start_grab(&mut self, plugin: &'static str) {
        self.grab = Some(plugin);
        self.stop_repeat(None);
        self.held.tap = None;
        self.set_keyboard(None);
        let pointer = self.seat.get_pointer().unwrap();
        let location = pointer.current_location();
        let motion = MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time: self.now().as_millis() as u32,
        };
        pointer.motion(self, None, &motion);
        pointer.frame(self);
        self.cursor_status = CursorImageStatus::default_named();
        self.queue_redraw();
    }

    /// Вернуть ввод: клавиатура — окну в фокусе (или лаунчеру), мышь —
    /// окну под курсором.
    pub fn end_grab(&mut self) {
        if self.grab.take().is_none() {
            return;
        }
        match self.exclusive_layer.clone() {
            Some(layer) => self.set_keyboard(Some(layer)),
            None => self.focus_window(self.workspaces[self.active].focused),
        }
        let location = self.seat.get_pointer().unwrap().current_location();
        let time = self.now().as_millis() as u32;
        self.pointer_to(location, time);
    }

    /// Монитор под точкой и точка на нём.
    pub fn monitor_point(&self, at: LogicalPoint<f64, Logical>) -> Option<(String, Point)> {
        let monitor = self.monitors.get(self.monitors.at(at.x, at.y)?)?;
        let local = Point::new(
            at.x.floor() as i32 - monitor.area.x,
            at.y.floor() as i32 - monitor.area.y,
        );
        Some((monitor.name.clone(), local))
    }

    /// Курсор сдвинулся, ввод у дополнения.
    pub fn grabbed_motion(&mut self, at: LogicalPoint<f64, Logical>) {
        if let Some((monitor, at)) = self.monitor_point(at) {
            self.ext_grabbed(&Input::Motion {
                monitor: &monitor,
                at,
            });
        }
    }

    /// Кнопка мыши, ввод у дополнения.
    pub fn grabbed_button(&mut self, code: u32, pressed: bool) {
        let location = self.seat.get_pointer().unwrap().current_location();
        let Some((monitor, at)) = self.monitor_point(location) else {
            return;
        };
        let button = match code {
            BTN_LEFT => Button::Left,
            BTN_RIGHT => Button::Right,
            BTN_MIDDLE => Button::Middle,
            other => Button::Other(other),
        };
        self.ext_grabbed(&Input::Button {
            monitor: &monitor,
            at,
            button,
            pressed,
        });
    }

    /// Прокрутка в щелчках, ввод у дополнения.
    pub fn grabbed_scroll(&mut self, x: f64, y: f64) {
        if x == 0.0 && y == 0.0 {
            return;
        }
        let location = self.seat.get_pointer().unwrap().current_location();
        let Some((monitor, at)) = self.monitor_point(location) else {
            return;
        };
        self.ext_grabbed(&Input::Scroll {
            monitor: &monitor,
            at,
            x,
            y,
        });
    }
}

fn logical(p: Point) -> LogicalPoint<f64, Logical> {
    LogicalPoint::from((p.x as f64, p.y as f64))
}

/// Окно или слой в `out`: его поверхность — в точке `at` монитора, потом всё
/// уменьшено в `zoom` раз к точке `anchor` и обрезано по `clip`.
#[allow(clippy::too_many_arguments)]
fn push_scaled(
    out: &mut Vec<WindowElement>,
    renderer: &mut GlesRenderer,
    what: &impl AsRenderElements<
        GlesRenderer,
        RenderElement = WaylandSurfaceRenderElement<GlesRenderer>,
    >,
    at: Point,
    anchor: Point,
    clip: Rect,
    zoom: (f64, f64),
    alpha: f32,
    scale: f64,
) {
    let loc = logical(at).to_physical(scale).to_i32_round();
    let anchor: LogicalPoint<i32, Physical> = logical(anchor).to_physical(scale).to_i32_round();
    let crop: Rectangle<i32, Physical> = Rectangle::new(
        logical(clip.loc()).to_physical(scale).to_i32_round(),
        (
            (clip.w as f64 * scale).round() as i32,
            (clip.h as f64 * scale).round() as i32,
        )
            .into(),
    );
    let surfaces: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
        what.render_elements(renderer, loc, Scale::from(scale), alpha);
    out.extend(surfaces.into_iter().filter_map(|e| {
        let scaled = RescaleRenderElement::from_element(e, anchor, zoom);
        CropRenderElement::from_element(scaled, scale, crop).map(WindowElement::Cropped)
    }));
}
