//! Куда композитор выводит картинку и откуда берёт ввод. Два способа:
//!
//! - `udev` — сам, на мониторы: DRM/KMS, ввод через libinput, права на
//!   устройства у сессии libseat. Так запускается с TTY;
//! - `winit` — окном внутри другого композитора, для разработки.
//!
//! Рисуют оба по требованию: что-то изменилось — `queue_redraw`, и кадр
//! будет нарисован. Ничего не меняется — композитор ничего не рисует.

mod cursor;
pub mod udev;
pub mod winit;

use std::time::Duration;

use alchemist_api::WindowId;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::{
    backend::{
        allocator::{Fourcc, dmabuf::Dmabuf},
        egl::EGLDevice,
        renderer::{
            Bind, Color32F, Frame, ImportDma, Offscreen, Renderer, Texture,
            element::{
                AsRenderElements, Kind, RenderElementStates,
                memory::MemoryRenderBufferRenderElement,
                solid::SolidColorRenderElement,
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
                texture::{TextureBuffer, TextureRenderElement},
                utils::{CropRenderElement, RescaleRenderElement},
            },
            gles::{
                GlesRenderer, GlesTexture,
                element::{PixelShaderElement, TextureShaderElement},
            },
            utils::draw_render_elements,
        },
    },
    delegate_dmabuf,
    desktop::{
        Window, layer_map_for_output,
        utils::{
            OutputPresentationFeedback, send_frames_surface_tree,
            surface_presentation_feedback_flags_from_states,
            take_presentation_feedback_surface_tree,
        },
    },
    input::pointer::CursorImageStatus,
    output::Output,
    render_elements,
    utils::{IsAlive, Logical, Physical, Point, Rectangle, Scale, Transform},
    wayland::dmabuf::{
        DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier,
    },
};
use tracing::warn;

use crate::{
    animation::{Snapshot, ZOOM_FROM},
    state::Alchemist,
};

/// Кого не видно и кому кадры даёт таймер, а не монитор.
#[derive(Debug, PartialEq, Eq)]
struct HiddenScope {
    /// Все окна, а не только со скрытых столов.
    all_windows: bool,
    /// Панели и обои.
    layers: bool,
    /// Сам блокировщик.
    lock: bool,
}

impl HiddenScope {
    fn new(locked: bool, dark: bool) -> Self {
        Self {
            // Под блокировкой монитор показывает только блокировщик.
            all_windows: locked || dark,
            layers: locked || dark,
            // Погашенный монитор не даёт кадров никому.
            lock: dark,
        }
    }
}

/// Фон там, где нет окон.
pub const BACKGROUND: [f32; 4] = [0.06, 0.06, 0.07, 1.0];

render_elements! {
    /// Что рисуется от окна: его поверхности или снимок закрывшегося.
    pub WindowElement<=GlesRenderer>;
    Surface = RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    // Панели и фон: без анимаций.
    Layer = WaylandSurfaceRenderElement<GlesRenderer>,
    Snapshot = RescaleRenderElement<TextureRenderElement<GlesTexture>>,
    // Сплошной цвет: затемнение стола под спецстолом, полоски вкладок.
    Solid = SolidColorRenderElement,
    // Украшения окна (рамка, ярлык): вместе с окном.
    Line = RescaleRenderElement<SolidColorRenderElement>,
    Picture = RescaleRenderElement<MemoryRenderBufferRenderElement<GlesRenderer>>,
    // Окно в виде дополнения: уменьшено и обрезано по своему месту.
    // Эффект дополнения: форма из шейдера и содержимое, обрезанное ею.
    Shape = PixelShaderElement,
    Masked = TextureShaderElement,
    Texture = TextureRenderElement<GlesTexture>,
    Cropped = CropRenderElement<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>>,
}

pub enum Backend {
    Winit(Box<winit::Winit>),
    Udev(Box<udev::Udev>),
}

impl Backend {
    pub fn renderer(&mut self) -> &mut GlesRenderer {
        match self {
            Self::Winit(winit) => winit.renderer(),
            Self::Udev(udev) => udev.renderer(),
        }
    }
}

impl Alchemist {
    /// На экране что-то изменилось: нарисовать новый кадр, когда монитор будет
    /// готов его показать.
    pub fn queue_redraw(&mut self) {
        match &mut self.backend {
            Some(Backend::Winit(winit)) => winit.queue_redraw(&self.loop_handle),
            Some(Backend::Udev(udev)) => udev.queue_redraw(&self.loop_handle),
            None => {}
        }
    }

    /// Нарисовать монитор `output` в буфер клиента (снимок экрана).
    pub fn render_capture(
        &mut self,
        output: &Output,
        cursor: bool,
        region: Rectangle<i32, smithay::utils::Buffer>,
        buffer: &smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer,
    ) -> anyhow::Result<()> {
        let mut backend = self
            .backend
            .take()
            .ok_or_else(|| anyhow::anyhow!("бэкенд занят"))?;
        let result = match &mut backend {
            Backend::Udev(udev) => self.capture_udev(udev, output, cursor, region, buffer),
            // Курсор во вложенном режиме рисует внешний композитор, а
            // значок перетаскивания — мы.
            Backend::Winit(winit) => {
                let renderer = winit.renderer();
                let mut elements = if cursor {
                    self.dnd_icon_elements(renderer, output)
                } else {
                    Vec::new()
                };
                elements.extend(self.scene_elements(renderer, output, self.now()));
                crate::screencopy::render(renderer, output, &elements, region, buffer)
            }
        };
        self.backend = Some(backend);
        result
    }

    /// Зажечь или погасить все мониторы. Внутри другого композитора — ничего.
    pub fn set_monitors_on(&mut self, on: bool) {
        if let Some(Backend::Udev(udev)) = &mut self.backend {
            udev.set_power(on, &self.loop_handle);
        }
        if on {
            // Конфиг мог поменяться, пока мониторы были погашены.
            self.apply_outputs();
            self.queue_redraw();
        } else if self.lock_pending() {
            // Тёмный экран ничего не показывает: блокировка уже надёжна.
            let names: Vec<String> = self.monitors.iter().map(|m| m.name.clone()).collect();
            for name in names {
                self.lock_frame_shown(&name);
            }
        }
    }

    pub fn monitors_off(&self) -> bool {
        matches!(&self.backend, Some(Backend::Udev(udev)) if udev.powered_off())
    }

    /// Переключиться на другую виртуальную консоль (Ctrl+Alt+F1…F12).
    /// Внутри другого композитора консоли не наши — ничего не делаем.
    pub fn change_vt(&mut self, vt: i32) {
        if let Some(Backend::Udev(udev)) = &mut self.backend {
            udev.change_vt(vt);
        }
    }

    /// Всё на мониторе сверху вниз: оверлей и панели, окна, нижний слой и
    /// фон. Координаты — монитора.
    pub fn scene_elements(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
        now: Duration,
    ) -> Vec<WindowElement> {
        // Под блокировкой — только блокировщик, без него — пустой экран.
        if self.is_locked() {
            let Some(surface) = self.lock_surface(&output.name()) else {
                return Vec::new();
            };
            let scale = Scale::from(output.current_scale().fractional_scale());
            let surfaces: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                render_elements_from_surface_tree(
                    renderer,
                    surface.wl_surface(),
                    (0, 0),
                    scale,
                    1.0,
                    Kind::Unspecified,
                );
            return surfaces.into_iter().map(WindowElement::Layer).collect();
        }
        let mut elements = Vec::new();
        self.push_gone_layers(&mut elements, renderer, output);
        elements.extend(self.layer_elements(renderer, output, self.layers_above(output)));
        elements.extend(self.window_elements(renderer, output, now));
        elements.extend(self.layer_elements(renderer, output, self.layers_below(output)));
        elements
    }

    /// Окна монитора для отрисовки, сверху вниз, в координатах монитора:
    /// вид дополнения (обзор), под ним — стол, если вид его не закрывает.
    pub fn window_elements(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
        now: Duration,
    ) -> Vec<WindowElement> {
        let Some(view) = self.views.shown.get(&output.name()) else {
            return self.desktop_elements(renderer, output, now);
        };
        let mut elements = self.view_elements(renderer, output, view);
        if !view.cover {
            elements.extend(self.desktop_elements(renderer, output, now));
        }
        elements
    }

    /// Окна стола монитора. Единственное место, где решается, что и где
    /// видно: здесь окна едут, появляются, тают, а столы сменяют друг друга.
    fn desktop_elements(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
        now: Duration,
    ) -> Vec<WindowElement> {
        let Some((ws, area)) = self.output_workspace(output) else {
            return Vec::new();
        };
        let scale = output.current_scale().fractional_scale();
        let size = (area.w as f64, area.h as f64);
        let origin = Point::<f64, Logical>::from((area.x as f64, area.y as f64));
        let mut elements = Vec::new();
        let name = output.name();

        // Спецстол — поверх всего, под ним затемнение. Появляется и
        // прячется вместе с ним.
        let special = self.monitors.by_name(&name).and_then(|m| m.over());
        let veil = self.animator.veils.get(&name);
        let shown = veil.map_or(1.0, |v| v.shown(now));
        let veil_zoom = ZOOM_FROM + (1.0 - ZOOM_FROM) * shown;
        if let Some(special) = special {
            for window in self.shown_windows(special).rev() {
                let (Some(loc), Some(id)) = (
                    self.space.element_location(window),
                    Alchemist::window_id(window),
                ) else {
                    continue;
                };
                let (dx, dy) = self.animator.offset(id, now);
                if self.push_effect_window(&mut elements, renderer, id, scale) {
                    continue;
                }
                let loc = loc.to_f64() + Point::from((dx, dy));
                let (alpha, zoom) = match self.animator.opening(id, now) {
                    Some(p) => (p.clamp(0.0, 1.0), ZOOM_FROM + (1.0 - ZOOM_FROM) * p),
                    None => (1.0, 1.0),
                };
                self.push_tabs(&mut elements, window, loc - origin, scale, alpha * shown);
                self.push_framed(
                    &mut elements,
                    renderer,
                    window,
                    loc - origin,
                    scale,
                    alpha * shown,
                    zoom * veil_zoom,
                    self.animator.stretch(id, size_of(window), now),
                );
            }
            self.push_gone_windows(&mut elements, renderer, special, scale);
            self.push_closing(&mut elements, special, origin, scale, now);
        }
        if let Some(veil) = veil.filter(|v| !v.showing) {
            self.push_closing(&mut elements, veil.workspace, origin, scale, now);
            for (window, loc) in veil.leaving.iter().rev() {
                self.push_tabs(&mut elements, window, loc.to_f64() - origin, scale, shown);
                self.push_framed(
                    &mut elements,
                    renderer,
                    window,
                    loc.to_f64() - origin,
                    scale,
                    shown,
                    veil_zoom,
                    None,
                );
            }
        }
        let dimmed = special.is_some() || veil.is_some_and(|v| !v.showing);
        if dimmed && let Some(dim) = self.dims.get(&name) {
            elements.push(WindowElement::Solid(SolidColorRenderElement::from_buffer(
                dim,
                (0, 0),
                scale,
                shown as f32,
                Kind::Unspecified,
            )));
        }

        // Плавающие окна соседних мониторов, заехавшие сюда, и окно, которое
        // тащат через границу: их видно на обоих мониторах.
        if let Some(index) = self.monitors.iter().position(|m| m.name == name) {
            for window in self.spilled(index).into_iter().rev() {
                let (Some(loc), Some(id)) = (
                    self.space.element_location(window),
                    Alchemist::window_id(window),
                ) else {
                    continue;
                };
                let (dx, dy) = self.animator.offset(id, now);
                let loc = loc.to_f64() + Point::from((dx, dy));
                self.push_framed(
                    &mut elements,
                    renderer,
                    window,
                    loc - origin,
                    scale,
                    1.0,
                    1.0,
                    None,
                );
            }
        }

        // Закрывающиеся — поверх всего.
        self.push_gone_windows(&mut elements, renderer, ws, scale);
        self.push_closing(&mut elements, ws, origin, scale, now);

        // Смена стола: новый въезжает, старый уезжает.
        let switch = self.animator.switches.get(&output.name());
        let (shift_new, shift_old) = switch.map_or((0.0, 0.0), |s| s.shifts(now));
        let along = |shift: f64| match switch {
            Some(s) if s.vertical => (0.0, shift * size.1),
            _ => (shift * size.0, 0.0),
        };

        // Подсказка, куда встанет окно, которое тащат: поверх окон — само
        // окно, которое под курсором, иначе закрыло бы её.
        let hint = self
            .drop_hint
            .as_ref()
            .filter(|(monitor, _)| *monitor == name)
            .map(|(_, rect)| {
                let at = Point::<f64, Logical>::from((rect.x as f64, rect.y as f64)) - origin;
                WindowElement::Solid(SolidColorRenderElement::from_buffer(
                    &self.hint_buffer,
                    at.to_physical(scale).to_i32_round(),
                    scale,
                    1.0,
                    Kind::Unspecified,
                ))
            });
        elements.extend(hint);
        for window in self.shown_windows(ws).rev() {
            let (Some(loc), Some(id)) = (
                self.space.element_location(window),
                Alchemist::window_id(window),
            ) else {
                continue;
            };
            let (dx, dy) = self.animator.offset(id, now);
            // Окно, которое дополнение перенесло на новый стол
            // (закреплённое), со столом не ездит.
            let (sx, sy) = if switch.is_some_and(|s| s.still.contains(&id)) {
                (0.0, 0.0)
            } else {
                along(shift_new)
            };
            if self.push_effect_window(&mut elements, renderer, id, scale) {
                continue;
            }
            let loc = loc.to_f64() + Point::from((dx + sx, dy + sy));
            let (alpha, zoom) = match self.animator.opening(id, now) {
                Some(p) => (p.clamp(0.0, 1.0), ZOOM_FROM + (1.0 - ZOOM_FROM) * p),
                None => (1.0, 1.0),
            };
            self.push_tabs(&mut elements, window, loc - origin, scale, alpha);
            self.push_framed(
                &mut elements,
                renderer,
                window,
                loc - origin,
                scale,
                alpha,
                zoom,
                self.animator.stretch(id, size_of(window), now),
            );
        }

        if let Some(switch) = switch {
            let (sx, sy) = along(shift_old);
            for (window, loc) in switch.leaving.iter().rev() {
                let loc = loc.to_f64() + Point::from((sx, sy));
                self.push_tabs(&mut elements, window, loc - origin, scale, 1.0);
                self.push_framed(
                    &mut elements,
                    renderer,
                    window,
                    loc - origin,
                    scale,
                    1.0,
                    1.0,
                    None,
                );
            }
        }
        elements
    }

    /// Окно с его украшениями.
    #[allow(clippy::too_many_arguments)]
    fn push_framed(
        &self,
        elements: &mut Vec<WindowElement>,
        renderer: &mut GlesRenderer,
        window: &Window,
        loc: Point<f64, Logical>,
        scale: f64,
        alpha: f64,
        zoom: f64,
        stretch: Option<(f64, f64)>,
    ) {
        let geometry = window.geometry().to_f64();
        let center = (loc + geometry.loc + geometry.size.downscale(2.0).to_point())
            .to_physical(scale)
            .to_i32_round();
        crate::decor::push(
            elements,
            renderer,
            self.decoration(Alchemist::window_id(window)),
            loc + geometry.loc,
            center,
            scale,
            alpha,
            zoom,
        );
        push_window(elements, renderer, window, loc, scale, alpha, zoom, stretch);
    }

    /// Полоска вкладок над окном `window`, если она у него есть. `loc` — где
    /// рисуется окно (его поверхность), в координатах монитора.
    fn push_tabs(
        &self,
        elements: &mut Vec<WindowElement>,
        window: &Window,
        loc: Point<f64, Logical>,
        scale: f64,
        alpha: f64,
    ) {
        let Some(tabs) = Alchemist::window_id(window).and_then(|id| self.tabs.get(&id)) else {
            return;
        };
        let start = loc
            + window.geometry().loc.to_f64()
            + Point::from((tabs.offset.x as f64, tabs.offset.y as f64));
        for (id, rect) in &tabs.segments {
            let Some(buffer) = self.tab_colors.get(id) else {
                continue;
            };
            let at = start + Point::from((rect.x as f64, rect.y as f64));
            elements.push(WindowElement::Solid(SolidColorRenderElement::from_buffer(
                buffer,
                at.to_physical(scale).to_i32_round(),
                scale,
                alpha as f32,
                Kind::Unspecified,
            )));
        }
    }

    /// Снимки закрывающихся окон стола `ws`: тают и уменьшаются.
    fn push_closing(
        &self,
        elements: &mut Vec<WindowElement>,
        ws: usize,
        origin: Point<f64, Logical>,
        scale: f64,
        now: Duration,
    ) {
        for closing in self.animator.closing.iter().filter(|c| c.workspace == ws) {
            let p = closing.anim.progress(now);
            let rect = closing.snapshot.rect.to_f64();
            let loc = (rect.loc - origin).to_physical(scale);
            let alpha = (1.0 - p).clamp(0.0, 1.0) as f32;
            let element = TextureRenderElement::from_texture_buffer(
                loc,
                &closing.snapshot.buffer,
                Some(alpha),
                None,
                Some(closing.snapshot.rect.size),
                Kind::Unspecified,
            );
            let center = (rect.loc + rect.size.downscale(2.0).to_point() - origin)
                .to_physical(scale)
                .to_i32_round();
            let zoom = 1.0 - (1.0 - ZOOM_FROM) * p;
            elements.push(WindowElement::Snapshot(RescaleRenderElement::from_element(
                element, center, zoom,
            )));
        }
    }

    /// Нарисованы кадры для всех мониторов, а анимация ещё идёт: нужен
    /// следующий. Закончившиеся анимации убираются.
    pub fn animations_continue(&mut self) -> bool {
        self.animator.prune(self.now());
        self.animator.active()
            || self.effects.active()
            || self.views.animating()
            || self.ornaments_move
    }

    /// Снять картинку окна, пока оно ещё на экране: по ней окно растает,
    /// когда его не станет.
    pub fn snapshot(&mut self, id: WindowId) -> Option<Snapshot> {
        let window = self.windows.get(&id)?.clone();
        let loc = self.space.element_location(&window)?;
        let ws = self.workspace_of(id)?;
        let monitor = self.monitors.get(self.monitors.of_workspace(ws)?)?;
        let scale = self
            .space
            .outputs()
            .find(|o| o.name() == monitor.name)?
            .current_scale()
            .fractional_scale();
        let (dx, dy) = self.animator.offset(id, self.now());
        let bbox = self.window_picture(id)?;
        let mut backend = self.backend.take()?;
        let shot = self.window_texture(backend.renderer(), id, scale, None, true);
        let shot = shot.map(|texture| {
            TextureBuffer::from_texture(backend.renderer(), texture, 1, Transform::Normal, None)
        });
        self.backend = Some(backend);
        match shot {
            Ok(buffer) => {
                let at = loc + bbox.loc + Point::from((dx.round() as i32, dy.round() as i32));
                Some(Snapshot {
                    buffer,
                    rect: Rectangle::new(at, bbox.size),
                })
            }
            Err(e) => {
                warn!("снимок окна: {e}");
                None
            }
        }
    }

    /// Что занимает картинка окна вместе с украшениями (рамка тает с
    /// окном), от начала его поверхности.
    pub fn window_picture(&self, id: WindowId) -> Option<Rectangle<i32, Logical>> {
        let window = self.windows.get(&id)?;
        let bbox = window.bbox();
        if bbox.is_empty() {
            return None;
        }
        Some(match crate::decor::bounds(self.decoration(Some(id))) {
            Some(r) => bbox.merge(Rectangle::new(r.loc + window.geometry().loc, r.size)),
            None => bbox,
        })
    }

    /// Окно с украшениями — в текстуру размером с `window_picture`.
    pub fn window_texture(
        &self,
        renderer: &mut GlesRenderer,
        id: WindowId,
        scale: f64,
        old: Option<GlesTexture>,
        wait: bool,
    ) -> anyhow::Result<GlesTexture> {
        let (Some(window), Some(bbox)) = (self.windows.get(&id), self.window_picture(id)) else {
            anyhow::bail!("окна уже нет");
        };
        let origin = Point::from((-bbox.loc.x, -bbox.loc.y));
        let mut elements = Vec::new();
        crate::decor::push(
            &mut elements,
            renderer,
            self.decoration(Some(id)),
            (origin + window.geometry().loc).to_f64(),
            (0, 0).into(),
            scale,
            1.0,
            1.0,
        );
        push_window(
            &mut elements,
            renderer,
            window,
            origin.to_f64(),
            scale,
            1.0,
            1.0,
            None,
        );
        render_texture(renderer, &elements, bbox.size, scale, old, wait)
    }

    /// Окна, видные на мониторе: им — сигнал рисовать дальше и отчёт о
    /// показе. Окна вне экрана (другой стол, край ленты) кадров не получают
    /// и не перерисовываются впустую.
    fn windows_on(&self, output: &Output) -> Vec<&Window> {
        let mut windows = Vec::new();
        let (Some((ws, _)), Some(geometry)) = (
            self.output_workspace(output),
            self.space.output_geometry(output),
        ) else {
            return windows;
        };
        let special = self.monitors.by_name(&output.name()).and_then(|m| m.over());
        let shown = self
            .shown_windows(ws)
            .chain(special.into_iter().flat_map(|s| self.shown_windows(s)));
        windows.extend(shown.filter(|window| {
            self.window_bbox(window)
                .is_some_and(|g| g.overlaps(geometry))
        }));
        // Окна в виде дополнения (обзор) видны, даже со скрытых столов.
        let views = self.view_windows(&output.name());
        windows.extend(views.iter().filter_map(|id| self.windows.get(id)));
        windows
    }

    /// Кадр показан: окнам на этом мониторе пора рисовать следующий.
    pub fn send_frames(&self, output: &Output) {
        let time = self.start_time.elapsed();
        let primary = |_: &_, _: &_| Some(output.clone());
        if self.is_locked() {
            if let Some(surface) = self.lock_surface(&output.name()) {
                send_frames_surface_tree(surface.wl_surface(), output, time, None, primary);
            }
            if let CursorImageStatus::Surface(surface) = &self.cursor_status {
                send_frames_surface_tree(surface, output, time, None, primary);
            }
            return;
        }
        for window in self.windows_on(output) {
            window.send_frame(output, time, None, primary);
        }
        for layer in layer_map_for_output(output).layers() {
            layer.send_frame(output, time, None, primary);
        }
        if let CursorImageStatus::Surface(surface) = &self.cursor_status {
            send_frames_surface_tree(surface, output, time, None, primary);
        }
        if let Some(icon) = &self.dnd_icon {
            send_frames_surface_tree(&icon.surface, output, time, None, primary);
        }
    }

    /// Скоро кадр тем, кого не видно: таймер на `[render] hidden-frames`, если
    /// он ещё не стоит. Зовётся на каждом коммите; когда никто ничего не
    /// коммитит, таймера нет вовсе и композитор не просыпается.
    pub fn hidden_frames_soon(&mut self) {
        let every = self.render.hidden_frames;
        if every == 0 || self.hidden_frames_armed {
            return;
        }
        let timer = Timer::from_duration(Duration::from_millis(every));
        let added = self.loop_handle.insert_source(timer, |_, _, state| {
            state.hidden_frames_armed = false;
            state.send_hidden_frames();
            TimeoutAction::Drop
        });
        self.hidden_frames_armed = added.is_ok();
    }

    /// Кадр тем, кого сейчас не показывает ни один монитор, — как у niri:
    /// иначе программа на скрытом столе замирает и не отвечает. Кадр
    /// получает только тот, кто его ждёт, и не чаще `hidden-frames`;
    /// показанным кадры даёт сам монитор.
    fn send_hidden_frames(&self) {
        let every = Duration::from_millis(self.render.hidden_frames);
        let Some(output) = self.space.outputs().next() else {
            return;
        };
        if every.is_zero() {
            return;
        }
        let scope = HiddenScope::new(self.is_locked(), self.monitors_off());
        // Таймер срабатывает не раньше срока: запас — на неточность часов.
        let throttle = Some(every.saturating_sub(every / 100));
        let time = self.start_time.elapsed();
        // Ни для кого монитор не главный: кадр идёт по сроку.
        let nobody = |_: &_, _: &_| None;
        let shown: Vec<&Window> = if scope.all_windows {
            Vec::new()
        } else {
            (self.space.outputs())
                .flat_map(|output| self.windows_on(output))
                .collect()
        };
        for window in self.windows.values().filter(|w| !shown.contains(w)) {
            window.send_frame(output, time, throttle, nobody);
        }
        if scope.layers {
            for output in self.space.outputs() {
                for layer in layer_map_for_output(output).layers() {
                    layer.send_frame(output, time, throttle, nobody);
                }
            }
        }
        if scope.lock {
            for surface in self.all_lock_surfaces() {
                send_frames_surface_tree(surface.wl_surface(), output, time, throttle, nobody);
            }
        }
    }

    /// Кадр ушёл на монитор: собрать с видного на нём просьбы сказать, когда
    /// кадр окажется на экране (wp_presentation). Ответ — по VBlank, а
    /// вложенно — сразу. По ним игры и видео ровняют свои кадры.
    pub fn presentation_feedback(
        &self,
        output: &Output,
        states: &RenderElementStates,
    ) -> OutputPresentationFeedback {
        let mut feedback = OutputPresentationFeedback::new(output);
        let primary = |_: &_, _: &_| Some(output.clone());
        let flags =
            |surface: &_, _: &_| surface_presentation_feedback_flags_from_states(surface, states);
        if self.is_locked() {
            if let Some(surface) = self.lock_surface(&output.name()) {
                take_presentation_feedback_surface_tree(
                    surface.wl_surface(),
                    &mut feedback,
                    primary,
                    flags,
                );
            }
            return feedback;
        }
        for window in self.windows_on(output) {
            window.take_presentation_feedback(&mut feedback, primary, flags);
        }
        for layer in layer_map_for_output(output).layers() {
            layer.take_presentation_feedback(&mut feedback, primary, flags);
        }
        feedback
    }

    /// Значок перетаскивания у курсора, если курсор на этом мониторе.
    pub fn dnd_icon_elements(
        &self,
        renderer: &mut GlesRenderer,
        output: &Output,
    ) -> Vec<WindowElement> {
        let Some(icon) = self.dnd_icon.as_ref().filter(|i| i.surface.alive()) else {
            return Vec::new();
        };
        let Some(geometry) = self.space.output_geometry(output) else {
            return Vec::new();
        };
        let pointer = self.seat.get_pointer().unwrap().current_location();
        if !geometry.to_f64().contains(pointer) {
            return Vec::new();
        }
        let scale = Scale::from(output.current_scale().fractional_scale());
        let at = (pointer - geometry.loc.to_f64() + icon.offset.to_f64())
            .to_physical(scale)
            .to_i32_round();
        let surfaces: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
            render_elements_from_surface_tree(
                renderer,
                &icon.surface,
                at,
                scale,
                1.0,
                Kind::Unspecified,
            );
        surfaces.into_iter().map(WindowElement::Layer).collect()
    }
}

/// Окно в `elements`: в точке `loc` монитора, с прозрачностью и масштабом
/// вокруг середины окна (`zoom`) или, пока окно меняет размер, растянутое
/// по ширине и высоте от левого верхнего угла (`stretch`).
#[allow(clippy::too_many_arguments)]
fn push_window(
    elements: &mut Vec<WindowElement>,
    renderer: &mut GlesRenderer,
    window: &Window,
    loc: Point<f64, Logical>,
    scale: f64,
    alpha: f64,
    zoom: f64,
    stretch: Option<(f64, f64)>,
) {
    let geometry = window.geometry().to_f64();
    let (origin, factor): (Point<i32, Physical>, Scale<f64>) = match stretch {
        Some(s) if (zoom - 1.0).abs() < 1e-6 => (
            (loc + geometry.loc).to_physical(scale).to_i32_round(),
            Scale::from(s),
        ),
        _ => (
            (loc + geometry.loc + geometry.size.downscale(2.0).to_point())
                .to_physical(scale)
                .to_i32_round(),
            Scale::from(zoom),
        ),
    };
    let loc: Point<i32, Physical> = loc.to_physical(scale).to_i32_round();
    let surfaces: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
        window.render_elements(renderer, loc, Scale::from(scale), alpha as f32);
    elements.extend(
        surfaces
            .into_iter()
            .map(|e| WindowElement::Surface(RescaleRenderElement::from_element(e, origin, factor))),
    );
}

/// Нынешний размер окна (без теней): от него считается растяжение.
fn size_of(window: &Window) -> (f64, f64) {
    let g = window.geometry();
    (f64::from(g.size.w), f64::from(g.size.h))
}

/// Элементы — в текстуру размера `size`. `old` пойдёт в дело, если подходит
/// по размеру. `wait` — дождаться видеокарты: текстура нужна и тогда, когда
/// клиент уже отдал свой буфер.
pub fn render_texture(
    renderer: &mut GlesRenderer,
    elements: &[WindowElement],
    size: smithay::utils::Size<i32, Logical>,
    scale: f64,
    old: Option<GlesTexture>,
    wait: bool,
) -> anyhow::Result<GlesTexture> {
    let size: smithay::utils::Size<i32, Physical> = size.to_physical_precise_ceil(scale);
    let wanted = size.to_logical(1).to_buffer(1, Transform::Normal);
    let mut texture = match old.filter(|t| t.size() == wanted) {
        Some(old) => old,
        None => renderer.create_buffer(Fourcc::Abgr8888, wanted)?,
    };
    {
        let mut target = renderer.bind(&mut texture)?;
        let all = Rectangle::from_size(size);
        let mut frame = renderer.render(&mut target, size, Transform::Normal)?;
        frame.clear(Color32F::TRANSPARENT, &[all])?;
        draw_render_elements(&mut frame, scale, elements, &[all])?;
        let done = frame.finish()?;
        if wait && done.wait().is_err() {
            warn!("снимок: видеокарта не дождалась");
        }
    }
    Ok(texture)
}

/// Глобал linux-dmabuf: через него программы с OpenGL и Vulkan отдают кадры
/// прямо в видеопамяти. Mesa ищет видеокарту по обратной связи dmabuf v4;
/// без неё (v3) такие программы на Mesa не запустятся.
fn dmabuf_global(renderer: &GlesRenderer, state: &mut Alchemist) -> DmabufGlobal {
    let formats = renderer.dmabuf_formats();
    let node = EGLDevice::device_for_display(renderer.egl_context().display())
        .and_then(|device| device.try_get_render_node());
    match node {
        Ok(Some(node)) => {
            match DmabufFeedbackBuilder::new(node.dev_id(), formats.clone()).build() {
                Ok(feedback) => {
                    return state
                        .dmabuf_state
                        .create_global_with_default_feedback::<Alchemist>(
                            &state.display_handle,
                            &feedback,
                        );
                }
                Err(e) => warn!("dmabuf v4: {e:?}; остаётся v3"),
            }
        }
        Ok(None) => {
            warn!("у EGL нет render node; dmabuf v3, OpenGL-программы на Mesa могут не запуститься")
        }
        Err(e) => {
            warn!("EGL-устройство: {e:?}; dmabuf v3, OpenGL-программы на Mesa могут не запуститься")
        }
    }
    state
        .dmabuf_state
        .create_global::<Alchemist>(&state.display_handle, formats)
}

impl DmabufHandler for Alchemist {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    /// Клиент принёс буфер: берём, только если видеокарта его откроет.
    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        let imported = self
            .backend
            .as_mut()
            .is_some_and(|b| b.renderer().import_dmabuf(&dmabuf, None).is_ok());
        if imported {
            let _ = notifier.successful::<Alchemist>();
        } else {
            notifier.failed();
        }
    }
}

delegate_dmabuf!(Alchemist);

#[cfg(test)]
mod tests {
    use super::HiddenScope;

    #[test]
    fn hidden_frames_reach_whoever_the_monitor_does_not_show() {
        // Обычно — только окна скрытых столов: панели и блокировщик на виду.
        let usual = HiddenScope::new(false, false);
        assert!(!usual.all_windows && !usual.layers && !usual.lock);
        // Под блокировкой монитор рисует только блокировщик.
        let locked = HiddenScope::new(true, false);
        assert!(locked.all_windows && locked.layers && !locked.lock);
        // Погашенные мониторы не дают кадров никому.
        let dark = HiddenScope::new(true, true);
        assert!(dark.all_windows && dark.layers && dark.lock);
    }
}
