//! Панель на краю экрана (wlr-layer-shell) или обычное окно (xdg-shell):
//! Wayland без winit, рисование на процессоре в общий с композитором буфер,
//! кадры — только когда что-то изменилось или едет анимация, и не чаще, чем
//! монитор их показывает.
//!
//! Клавиатуру панель получает по требованию: композитор отдаёт её, когда по
//! панели щёлкнули (или его сочетанием), и не отнимает у окон просто так.

mod dnd;
mod keys;

use std::time::Instant;

use accesskit::{ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, TreeUpdate};
use anyhow::{Context, Result};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    data_device_manager::{DataDeviceManagerState, data_device::DataDevice},
    delegate_dispatch2, delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{EventLoop, Interest, LoopHandle, Mode, PostAction, channel, generic::Generic},
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, QueueHandle,
            globals::registry_queue_init,
            protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
        },
        protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
            Shape, WpCursorShapeDeviceV1,
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{
            PointerEvent, PointerEventKind, PointerHandler, cursor_shape::CursorShapeManager,
        },
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        xdg::{
            XdgShell,
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use tracing::warn;
use vello_cpu::kurbo::Point;

use crate::{
    paint::Painter,
    theme::ThemeSource,
    ui::Ui,
    widget::{Input, Response},
};

const BTN_LEFT: u32 = 0x110;

/// Где и какая панель.
pub struct PanelSpec {
    /// Имя слоя: по нему композитор узнаёт панель (правила, анимации).
    pub namespace: String,
    /// Высота в логических точках.
    pub height: u32,
    /// Внизу экрана, иначе вверху.
    pub bottom: bool,
}

/// Окно программы: где и какого размера, решает композитор.
pub struct WindowSpec {
    pub title: String,
    /// По нему композитор узнаёт программу (правила окон).
    pub app_id: String,
    /// Размер, если композитор не задаст свой.
    pub width: u32,
    pub height: u32,
}

enum Kind {
    Panel(PanelSpec),
    Window(WindowSpec),
}

/// На чём рисуем: панель или окно.
enum Surface {
    Layer(LayerSurface),
    Window(Window),
}

impl Surface {
    fn wl_surface(&self) -> &wl_surface::WlSurface {
        match self {
            Surface::Layer(layer) => layer.wl_surface(),
            Surface::Window(window) => window.wl_surface(),
        }
    }

    fn commit(&self) {
        self.wl_surface().commit();
    }
}

/// Обработчик того, что сообщили виджеты: `(ui, id, что)`.
pub type OnResponse = Box<dyn FnMut(&mut Ui, &str, Response)>;

enum Access {
    Activate,
    Action(ActionRequest),
}

struct App {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    loop_handle: LoopHandle<'static, App>,
    qh: QueueHandle<App>,
    shm: Shm,
    pool: SlotPool,
    surface: Surface,
    /// Держат протоколы панелей и окон, пока живёт программа.
    _shells: (Option<LayerShell>, Option<XdgShell>),
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    mods: Modifiers,
    /// Номер последнего нажатия клавиши: с ним композитор разрешит положить
    /// в буфер обмена.
    key_serial: u32,
    /// Форма курсора над панелью (cursor-shape). Нет протокола — курсор
    /// остаётся, какой был.
    cursor_shapes: Option<CursorShapeManager>,
    cursor_shape: Option<WpCursorShapeDeviceV1>,
    /// Номер последнего нажатия: с ним композитор разрешит начать
    /// перетаскивание.
    press_serial: u32,
    /// Перетаскивание между программами. Нет протокола — его просто нет.
    data_devices: Option<DataDeviceManagerState>,
    data_device: Option<DataDevice>,
    dnd: dnd::State,
    format: wl_shm::Format,
    configured: bool,
    width: u32,
    height: u32,
    scale: i32,
    painter: Painter,
    ui: Ui,
    on: OnResponse,
    start: Instant,
    /// Картинка устарела.
    dirty: bool,
    /// Ждём от композитора знака, что прошлый кадр показан.
    frame_pending: bool,
    access: accesskit_unix::Adapter,
    /// Откуда тема, если программа меняет её на ходу (`Ui::follow`).
    theme: Option<ThemeSource>,
    exit: bool,
}

/// Открыть панель и жить до её закрытия.
pub fn run_panel(spec: PanelSpec, ui: Ui, on: OnResponse) -> Result<()> {
    run(Kind::Panel(spec), ui, on)
}

/// Открыть окно и жить до его закрытия.
pub fn run_window(spec: WindowSpec, ui: Ui, on: OnResponse) -> Result<()> {
    run(Kind::Window(spec), ui, on)
}

fn run(kind: Kind, mut ui: Ui, on: OnResponse) -> Result<()> {
    let conn = Connection::connect_to_env().context("нет Wayland-дисплея")?;
    let (globals, queue) = registry_queue_init(&conn).context("реестр Wayland")?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<'static, App> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), queue)
        .insert(event_loop.handle())
        .map_err(|e| anyhow::anyhow!("цикл событий: {e}"))?;

    let compositor = CompositorState::bind(&globals, &qh).context("нет wl_compositor")?;
    let shm = Shm::bind(&globals, &qh).context("нет wl_shm")?;
    // В этом порядке байты RGBA лежат так же, как их рисует vello_cpu; нет —
    // переставим каналы сами.
    let format = if shm.formats().contains(&wl_shm::Format::Abgr8888) {
        wl_shm::Format::Abgr8888
    } else {
        wl_shm::Format::Argb8888
    };

    let wl_surface = compositor.create_surface(&qh);
    let (surface, shells, width, height) = match kind {
        Kind::Panel(spec) => {
            let layer_shell = LayerShell::bind(&globals, &qh)
                .context("композитор не умеет панели (layer-shell)")?;
            let layer = layer_shell.create_layer_surface(
                &qh,
                wl_surface,
                Layer::Top,
                Some(spec.namespace.clone()),
                None,
            );
            let edge = if spec.bottom {
                Anchor::BOTTOM
            } else {
                Anchor::TOP
            };
            layer.set_anchor(edge | Anchor::LEFT | Anchor::RIGHT);
            layer.set_size(0, spec.height);
            layer.set_exclusive_zone(spec.height as i32);
            layer.set_keyboard_interactivity(KeyboardInteractivity::OnDemand);
            layer.commit();
            (
                Surface::Layer(layer),
                (Some(layer_shell), None),
                0,
                spec.height,
            )
        }
        Kind::Window(spec) => {
            let xdg =
                XdgShell::bind(&globals, &qh).context("композитор не умеет окна (xdg-shell)")?;
            // Рамку и заголовок — композитору, если он их рисует.
            let window = xdg.create_window(wl_surface, WindowDecorations::RequestServer, &qh);
            window.set_title(spec.title);
            window.set_app_id(spec.app_id);
            window.set_min_size(Some((160, 80)));
            window.commit();
            (
                Surface::Window(window),
                (None, Some(xdg)),
                spec.width,
                spec.height,
            )
        }
    };

    let (access_tx, access_rx) = channel::channel::<Access>();
    event_loop
        .handle()
        .insert_source(access_rx, |event, _, panel| {
            if let channel::Event::Msg(message) = event {
                panel.on_access(message);
            }
        })
        .map_err(|e| anyhow::anyhow!("цикл событий: {e}"))?;
    let access = accesskit_unix::Adapter::new(
        Activation(access_tx.clone()),
        Actions(access_tx),
        Deactivation,
    );

    // Тема на ходу: какой-то её слой поменяли — перечитать все.
    let theme = ui.take_source();
    for watch in theme.iter().flat_map(ThemeSource::watch) {
        event_loop
            .handle()
            .insert_source(
                Generic::new(watch, Interest::READ, Mode::Level),
                |_, watch, app| {
                    if watch.as_ref().changed().unwrap_or(true) {
                        app.reload_theme();
                    }
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| anyhow::anyhow!("цикл событий: {e}"))?;
    }

    let mut panel = App {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        compositor,
        loop_handle: event_loop.handle(),
        qh: qh.clone(),
        cursor_shapes: CursorShapeManager::bind(&globals, &qh).ok(),
        cursor_shape: None,
        press_serial: 0,
        data_devices: DataDeviceManagerState::bind(&globals, &qh).ok(),
        data_device: None,
        dnd: dnd::State::default(),
        pool: SlotPool::new(width.max(256) as usize * height as usize * 4, &shm)
            .context("общая память")?,
        shm,
        surface,
        _shells: shells,
        pointer: None,
        keyboard: None,
        mods: Modifiers::default(),
        key_serial: 0,
        format,
        configured: false,
        width,
        height,
        scale: 1,
        painter: Painter::new(),
        ui,
        on,
        start: Instant::now(),
        dirty: true,
        frame_pending: false,
        access,
        theme,
        exit: false,
    };

    while !panel.exit {
        event_loop.dispatch(None, &mut panel)?;
        if panel.dirty && !panel.frame_pending {
            panel.draw(&qh);
        }
    }
    Ok(())
}

impl App {
    fn now(&self) -> std::time::Duration {
        self.start.elapsed()
    }

    /// Собрать тему из слоёв заново. Сломанная — остаётся прежняя.
    fn reload_theme(&mut self) {
        let Some(source) = &self.theme else { return };
        match source.load() {
            Ok(theme) => {
                if self.ui.set_theme(theme) {
                    (self.on)(&mut self.ui, "", Response::ThemeChanged);
                    self.dirty = true;
                }
            }
            Err(e) => warn!("тема осталась прежней: {e:#}"),
        }
    }

    fn draw(&mut self, qh: &QueueHandle<Self>) {
        if !self.configured || self.width == 0 {
            return;
        }
        let now = self.now();
        let (w, h) = (
            self.width as i32 * self.scale,
            self.height as i32 * self.scale,
        );
        let (buffer, canvas) = match self.pool.create_buffer(w, h, w * 4, self.format) {
            Ok(b) => b,
            Err(e) => {
                warn!("буфер {w}×{h}: {e}");
                return;
            }
        };
        self.ui
            .resize(f64::from(self.width), f64::from(self.height));
        self.painter
            .begin(w as u16, h as u16, f64::from(self.scale));
        self.ui.paint(&mut self.painter, now);
        self.painter.finish(canvas);
        if self.format == wl_shm::Format::Argb8888 {
            for px in canvas.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
        }
        let surface = self.surface.wl_surface();
        surface.damage_buffer(0, 0, w, h);
        surface.frame(qh, FrameCallbackData(surface.clone()));
        if let Err(e) = buffer.attach_to(surface) {
            warn!("буфер не прикрепить: {e}");
        }
        self.surface.commit();
        self.frame_pending = true;
        self.dirty = self.ui.animating(now);
    }

    /// Виджеты что-то сообщили: программе — разобраться, диктору — новое
    /// дерево, на экран — новый кадр.
    fn handle(&mut self, responses: Vec<(String, Response)>) {
        for (id, response) in &responses {
            (self.on)(&mut self.ui, id, response.clone());
        }
        if !responses.is_empty() {
            self.update_access();
        }
        if self.ui.animating(self.now()) || !responses.is_empty() {
            self.dirty = true;
        }
    }

    fn update_access(&mut self) {
        let now = self.now();
        let ui = &mut self.ui;
        self.access.update_if_active(|| ui.access_tree(now));
    }

    /// Клавиша нажата или повторяется, пока её держат.
    fn on_key(&mut self, event: KeyEvent) {
        let key = keys::key(&event, &self.mods);
        let now = self.now();
        let responses = self.ui.key(&key, now);
        self.handle(responses);
        if let Some(text) = self.ui.take_copy() {
            self.copy(text);
        }
        if let Some(target) = self.ui.take_paste() {
            self.paste(target);
        }
        // Фокус мог перейти — диктору новое дерево.
        self.update_access();
        self.dirty = true;
    }

    fn data_device(&mut self, qh: &QueueHandle<Self>, seat: &wl_seat::WlSeat) {
        if self.data_device.is_none() {
            self.data_device = self
                .data_devices
                .as_ref()
                .map(|m| m.get_data_device(qh, seat));
        }
    }

    fn on_access(&mut self, message: Access) {
        match message {
            Access::Activate => self.update_access(),
            Access::Action(request) => {
                let now = self.now();
                let responses: Vec<_> = self.ui.access_action(&request, now).into_iter().collect();
                self.handle(responses);
                self.dirty = true;
            }
        }
    }
}

// Дерево доступности строится в потоке программы: AccessKit зовёт эти
// обработчики из своего, они только передают просьбу.
struct Activation(channel::Sender<Access>);
struct Actions(channel::Sender<Access>);
struct Deactivation;

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        let _ = self.0.send(Access::Activate);
        None
    }
}

impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        let _ = self.0.send(Access::Action(request));
    }
}

impl DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {}
}

impl CompositorHandler for App {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        factor: i32,
    ) {
        if factor != self.scale {
            self.scale = factor.max(1);
            self.surface.wl_surface().set_buffer_scale(self.scale);
            self.dirty = true;
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.frame_pending = false;
        if self.dirty {
            self.draw(qh);
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for App {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl LayerShellHandler for App {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.exit = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let (w, h) = configure.new_size;
        if w > 0 {
            self.width = w;
        }
        if h > 0 {
            self.height = h;
        }
        self.configured = true;
        self.dirty = true;
        self.frame_pending = false;
    }
}

impl WindowHandler for App {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.exit = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &Window,
        configure: WindowConfigure,
        _: u32,
    ) {
        // Размера нет — решать нам: остаётся прежний.
        if let Some(w) = configure.new_size.0 {
            self.width = w.get();
        }
        if let Some(h) = configure.new_size.1 {
            self.height = h.get();
        }
        self.configured = true;
        self.dirty = true;
        self.frame_pending = false;
    }
}

impl SeatHandler for App {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            match self.seats.get_pointer(qh, &seat) {
                Ok(pointer) => {
                    self.cursor_shape = self
                        .cursor_shapes
                        .as_ref()
                        .map(|m| m.get_shape_device(&pointer, qh));
                    self.pointer = Some(pointer);
                }
                Err(e) => warn!("мышь: {e}"),
            }
            self.data_device(qh, &seat);
        }
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            let keyboard = self.seats.get_keyboard_with_repeat(
                qh,
                &seat,
                None,
                self.loop_handle.clone(),
                Box::new(|panel, _, event| panel.on_key(event)),
            );
            match keyboard {
                Ok(keyboard) => self.keyboard = Some(keyboard),
                Err(e) => warn!("клавиатура: {e}"),
            }
            self.data_device(qh, &seat);
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer
            && let Some(pointer) = self.pointer.take()
        {
            if let Some(shape) = self.cursor_shape.take() {
                shape.destroy();
            }
            pointer.release();
        }
        if capability == Capability::Keyboard
            && let Some(keyboard) = self.keyboard.take()
        {
            keyboard.release();
            let now = self.now();
            self.ui.keyboard_focus(false, now);
            self.dirty = true;
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for App {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        let now = self.now();
        let mut responses = Vec::new();
        for event in events {
            if &event.surface != self.surface.wl_surface() {
                continue;
            }
            let at = Point::new(event.position.0, event.position.1);
            let input = match event.kind {
                PointerEventKind::Enter { serial } => {
                    if let Some(shape) = &self.cursor_shape {
                        shape.set_shape(serial, Shape::Default);
                    }
                    Input::Enter(at)
                }
                PointerEventKind::Leave { .. } => Input::Leave,
                PointerEventKind::Motion { .. } => Input::Move(at),
                PointerEventKind::Press { button, serial, .. } if button == BTN_LEFT => {
                    self.press_serial = serial;
                    Input::Press(at)
                }
                PointerEventKind::Release { button, .. } if button == BTN_LEFT => {
                    Input::Release(at)
                }
                PointerEventKind::Axis { vertical, .. } => {
                    let steps = if vertical.discrete != 0 {
                        f64::from(vertical.discrete)
                    } else {
                        vertical.absolute / 15.0
                    };
                    if steps == 0.0 {
                        continue;
                    }
                    Input::Scroll(steps)
                }
                _ => continue,
            };
            responses.extend(self.ui.pointer(input, now));
        }
        self.handle(responses);
        if let Some(drag) = self.ui.take_drag() {
            self.start_drag(qh, drag);
        }
        self.dirty = true;
    }
}

impl KeyboardHandler for App {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        serial: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        if surface == self.surface.wl_surface() {
            self.key_serial = serial;
            let now = self.now();
            self.ui.keyboard_focus(true, now);
            self.update_access();
            self.dirty = true;
        }
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
        let now = self.now();
        self.ui.keyboard_focus(false, now);
        self.update_access();
        self.dirty = true;
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        self.key_serial = serial;
        self.on_key(event);
    }

    /// Повтор от самого композитора (wl_keyboard 10); у остальных повторяет
    /// sctk, через тот же `on_key`.
    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.on_key(event);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.mods = modifiers;
    }
}

impl ShmHandler for App {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(App);
delegate_dispatch2!(App);
