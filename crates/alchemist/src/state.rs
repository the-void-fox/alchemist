//! Состояние композитора и всё, что он делает с окнами.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    process::{Command as Process, Stdio},
    sync::Arc,
    time::Instant,
};

use alchemist_api::{Placement, Point, Rect, Response, Size, WindowId, WindowInfo};
use anyhow::{Result, anyhow};
use smithay::{
    desktop::{PopupManager, Space, Window, WindowSurfaceType},
    input::{
        Seat, SeatState,
        keyboard::{Keycode, XkbConfig},
        pointer::CursorImageStatus,
    },
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, LoopSignal, Mode, PostAction, generic::Generic,
        },
        wayland_protocols::xdg::shell::server::xdg_toplevel::State as ToplevelState,
        wayland_server::{
            Display, DisplayHandle,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::wl_surface::WlSurface,
        },
    },
    utils::{Logical, Point as LogicalPoint, Rectangle, SERIAL_COUNTER},
    wayland::{
        compositor::{CompositorClientState, CompositorState, with_states},
        dmabuf::DmabufState,
        output::OutputManagerState,
        selection::data_device::DataDeviceState,
        shell::xdg::{XdgShellState, XdgToplevelSurfaceData},
        shm::ShmState,
        socket::ListeningSocketSource,
    },
};
use tracing::{debug, info, trace, warn};

use crate::{
    backend::Backend,
    binds::{Action, Bind, Mods},
    config::InputConfig,
    plugins::{Layouts, Registry},
    workspace::{Env, Workspace},
};

/// Рабочих столов — по цифрам на клавиатуре.
pub const WORKSPACES: usize = 9;

/// Что композитор берёт из конфига.
pub struct Setup {
    pub registry: Registry,
    pub layouts: Layouts,
    pub binds: Vec<Bind>,
    /// Что значит «Mod».
    pub modkey: Mods,
    pub input: InputConfig,
}

pub struct Alchemist {
    pub start_time: Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,
    pub loop_handle: LoopHandle<'static, Self>,
    pub loop_signal: LoopSignal,

    pub space: Space<Window>,
    pub popups: PopupManager,
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub shm_state: ShmState,
    /// Не читается, но держит живыми глобалы wl_output и xdg-output.
    pub _output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Self>,
    pub data_device_state: DataDeviceState,
    pub seat: Seat<Self>,
    pub dmabuf_state: DmabufState,
    /// Вывод на экран. Появляется сразу после `Alchemist::new`.
    pub backend: Option<Backend>,
    /// Что программа под курсором просит рисовать вместо стрелки.
    pub cursor_status: CursorImageStatus,

    pub registry: Registry,
    pub cycle: Vec<String>,
    pub binds: Vec<Bind>,
    pub modkey: Mods,
    /// Клавиши, чьё нажатие ушло в сочетание: их отпускание клиенту тоже не
    /// нужно, он не видел нажатия.
    pub suppressed: HashSet<Keycode>,

    pub windows: HashMap<WindowId, Window>,
    /// Геометрия окна при последней раскладке: изменилась — раскладываем заново.
    geometries: HashMap<WindowId, Rectangle<i32, Logical>>,
    next_window: u64,
    pub workspaces: Vec<Workspace>,
    pub active: usize,
}

impl Alchemist {
    pub fn new(
        event_loop: &mut EventLoop<'static, Self>,
        display: Display<Self>,
        setup: Setup,
    ) -> Result<Self> {
        let dh = display.handle();
        let compositor_state = CompositorState::new::<Self>(&dh);
        let xdg_shell_state = XdgShellState::new::<Self>(&dh);
        let shm_state = ShmState::new::<Self>(&dh, vec![]);
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let mut seat_state = SeatState::new();

        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "seat0");
        let input = &setup.input;
        let xkb = XkbConfig {
            layout: &input.xkb_layout,
            variant: &input.xkb_variant,
            options: input.xkb_options.clone(),
            ..XkbConfig::default()
        };
        seat.add_keyboard(xkb, input.repeat_delay, input.repeat_rate)
            .map_err(|e| anyhow!("раскладка клавиатуры из [input]: {e:?}"))?;
        seat.add_pointer();

        let workspaces = setup
            .layouts
            .workspaces
            .iter()
            .map(|name| Ok(Workspace::new(name, setup.registry.new_layout(name)?)))
            .collect::<Result<Vec<_>>>()?;

        let socket_name = Self::listen(display, event_loop)?;

        Ok(Self {
            start_time: Instant::now(),
            socket_name,
            display_handle: dh,
            loop_handle: event_loop.handle(),
            loop_signal: event_loop.get_signal(),
            space: Space::default(),
            popups: PopupManager::default(),
            compositor_state,
            xdg_shell_state,
            shm_state,
            _output_manager_state: output_manager_state,
            seat_state,
            data_device_state,
            seat,
            dmabuf_state: DmabufState::new(),
            backend: None,
            cursor_status: CursorImageStatus::default_named(),
            registry: setup.registry,
            cycle: setup.layouts.cycle,
            binds: setup.binds,
            modkey: setup.modkey,
            suppressed: HashSet::new(),
            windows: HashMap::new(),
            geometries: HashMap::new(),
            next_window: 1,
            workspaces,
            active: 0,
        })
    }

    /// Сокет для клиентов (имя выбирается свободное: wayland-1, wayland-2…).
    fn listen(
        display: Display<Self>,
        event_loop: &mut EventLoop<'static, Self>,
    ) -> Result<OsString> {
        let socket = ListeningSocketSource::new_auto()?;
        let name = socket.socket_name().to_os_string();
        let handle = event_loop.handle();
        handle
            .insert_source(socket, |stream, _, state| {
                if let Err(e) = state
                    .display_handle
                    .insert_client(stream, Arc::new(ClientState::default()))
                {
                    warn!("клиент не подключился: {e}");
                }
            })
            .map_err(|e| anyhow!("сокет Wayland: {e}"))?;
        handle
            .insert_source(
                Generic::new(display, Interest::READ, Mode::Level),
                |_, display, state| {
                    // SAFETY: Display живёт в этом источнике и не удаляется, пока
                    // цикл событий работает.
                    unsafe {
                        display.get_mut().dispatch_clients(state).unwrap();
                    }
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| anyhow!("цикл событий Wayland: {e}"))?;
        Ok(name)
    }

    // ── Окна ────────────────────────────────────────────────────────────

    pub fn window_id(window: &Window) -> Option<WindowId> {
        window.user_data().get::<WindowId>().copied()
    }

    pub fn window_by_surface(&self, surface: &WlSurface) -> Option<(WindowId, Window)> {
        self.windows
            .iter()
            .find(|(_, w)| w.toplevel().is_some_and(|t| t.wl_surface() == surface))
            .map(|(id, w)| (*id, w.clone()))
    }

    /// Клиент создал окно. В макет оно попадёт с первым коммитом, когда уже
    /// известны его app_id и заголовок.
    pub fn new_window(&mut self, window: Window) {
        let id = WindowId(self.next_window);
        self.next_window += 1;
        window.user_data().insert_if_missing(|| id);
        self.windows.insert(id, window);
    }

    fn info(&self, id: WindowId) -> WindowInfo {
        let mut info = WindowInfo::new(id);
        if let Some(toplevel) = self.windows.get(&id).and_then(|w| w.toplevel()) {
            with_states(toplevel.wl_surface(), |states| {
                if let Some(data) = states.data_map.get::<XdgToplevelSurfaceData>() {
                    let data = data.lock().unwrap();
                    info.app_id = data.app_id.clone();
                    info.title = data.title.clone();
                }
            });
        }
        info
    }

    fn workspace_of(&self, id: WindowId) -> Option<usize> {
        self.workspaces
            .iter()
            .position(|ws| ws.windows.contains(&id))
    }

    /// Коммит окна. Первый — ставим окно в макет и шлём ему первый configure
    /// с размером, который выбрал макет.
    pub fn toplevel_commit(&mut self, id: WindowId, window: &Window) {
        let Some(toplevel) = window.toplevel() else {
            return;
        };
        if !toplevel.is_initial_configure_sent() {
            if self.workspace_of(id).is_none() {
                let info = self.info(id);
                debug!(?info, "новое окно");
                let active = self.active;
                self.with_workspace(active, |ws, env| ws.add(&info, env));
                self.focus_window(Some(id));
            }
            toplevel.send_configure();
            return;
        }
        let geometry = window.geometry();
        if self.geometries.insert(id, geometry) != Some(geometry) {
            self.relayout();
        }
    }

    /// Окно закрылось.
    pub fn window_destroyed(&mut self, id: WindowId) {
        let window = self.windows.remove(&id);
        self.geometries.remove(&id);
        if let Some(window) = &window {
            self.space.unmap_elem(window);
            self.queue_redraw();
        }
        let Some(ws) = self.workspace_of(id) else {
            return;
        };
        self.with_workspace(ws, |ws, env| ws.remove(id, env));
        if ws == self.active {
            self.focus_window(self.workspaces[ws].focused);
        }
    }

    // ── Раскладка ───────────────────────────────────────────────────────

    /// Главный монитор: на нём столы и окна. Это тот, что стоит в начале
    /// координат, а нет такого — первый. Столы на каждом мониторе — потом.
    pub fn main_output_geometry(&self) -> Option<Rectangle<i32, Logical>> {
        let geometries = self
            .space
            .outputs()
            .filter_map(|o| self.space.output_geometry(o));
        let mut first = None;
        for geometry in geometries {
            if geometry.loc == (0, 0).into() {
                return Some(geometry);
            }
            first.get_or_insert(geometry);
        }
        first
    }

    /// Точка на каком-нибудь мониторе, ближайшая к `pos`: курсор не уходит
    /// за края экранов.
    pub fn clamp_to_outputs(&self, pos: LogicalPoint<f64, Logical>) -> LogicalPoint<f64, Logical> {
        let mut best: Option<(f64, LogicalPoint<f64, Logical>)> = None;
        for output in self.space.outputs() {
            let Some(g) = self.space.output_geometry(output) else {
                continue;
            };
            let g = g.to_f64();
            // Правый и нижний край — уже за монитором.
            let x = pos.x.clamp(g.loc.x, g.loc.x + g.size.w - 1.0);
            let y = pos.y.clamp(g.loc.y, g.loc.y + g.size.h - 1.0);
            let distance = (x - pos.x).powi(2) + (y - pos.y).powi(2);
            if best.is_none_or(|(d, _)| distance < d) {
                best = Some((distance, (x, y).into()));
            }
        }
        best.map_or(pos, |(_, p)| p)
    }

    /// Стол `index` вместе с тем, что его макету нужно знать. Поля берутся по
    /// отдельности, поэтому стол можно менять, пока макет смотрит на окна.
    fn with_workspace<R>(&mut self, index: usize, f: impl FnOnce(&mut Workspace, &Env) -> R) -> R {
        let area = self
            .main_output_geometry()
            .map_or(Rect::default(), |g| Rect::new(0, 0, g.size.w, g.size.h));
        let geometries = &self.geometries;
        let sizes = |id: WindowId| {
            geometries
                .get(&id)
                .map_or(Size::default(), |g| Size::new(g.size.w, g.size.h))
        };
        let env = Env {
            area,
            sizes: &sizes,
        };
        f(&mut self.workspaces[index], &env)
    }

    /// Спросить макет активного стола, где стоят окна, и поставить их туда.
    pub fn relayout(&mut self) {
        let Some(output) = self.main_output_geometry() else {
            return;
        };
        let active = self.active;
        let placements = self.with_workspace(active, |ws, env| ws.arrange(env));
        let focused = self.workspaces[active].focused;
        trace!(layout = %self.workspaces[active].layout, ?focused, ?placements, "раскладка");

        let shown: HashSet<WindowId> = placements.iter().map(|p| p.id).collect();
        for id in &self.workspaces[active].windows {
            if !shown.contains(id)
                && let Some(window) = self.windows.get(id)
            {
                self.space.unmap_elem(window);
            }
        }
        // map_element кладёт окно наверх: идём снизу вверх, как ответил макет.
        for placement in placements {
            let Some(window) = self.windows.get(&placement.id) else {
                continue;
            };
            configure(window, &placement, focused == Some(placement.id));
            // Макет ставит само окно, а у Space — его поверхность вместе с
            // тенями, которые рисует клиент.
            let shadow = window.geometry().loc;
            let loc = (
                output.loc.x + placement.loc.x - shadow.x,
                output.loc.y + placement.loc.y - shadow.y,
            );
            self.space.map_element(window.clone(), loc, false);
        }
        self.queue_redraw();
    }

    /// Фокус окну (или никому) на активном столе.
    pub fn focus_window(&mut self, id: Option<WindowId>) {
        let ws = &mut self.workspaces[self.active];
        match id {
            Some(id) => ws.focus(id),
            None => ws.focused = None,
        }
        let surface = id
            .and_then(|id| self.windows.get(&id))
            .and_then(|w| w.toplevel())
            .map(|t| t.wl_surface().clone());
        let keyboard = self
            .seat
            .get_keyboard()
            .expect("клавиатура добавлена при запуске");
        keyboard.set_focus(self, surface, SERIAL_COUNTER.next_serial());
        self.relayout();
    }

    /// Левый верхний угол окна на мониторе, как его видит макет.
    pub fn window_loc(&self, window: &Window) -> Option<Point> {
        let output = self.main_output_geometry()?;
        let loc = self.space.element_location(window)? + window.geometry().loc - output.loc;
        Some(Point::new(loc.x, loc.y))
    }

    /// Окно тащат мышью. `false` — макет так не умеет.
    pub fn drag_window(&mut self, id: WindowId, to: Point) -> bool {
        let active = self.active;
        let moved = self.with_workspace(active, |ws, env| ws.drag(id, to, env));
        if moved {
            self.relayout();
        }
        moved
    }

    pub fn surface_under(
        &self,
        pos: LogicalPoint<f64, Logical>,
    ) -> Option<(WlSurface, LogicalPoint<f64, Logical>)> {
        self.space
            .element_under(pos)
            .and_then(|(window, location)| {
                window
                    .surface_under(pos - location.to_f64(), WindowSurfaceType::ALL)
                    .map(|(s, p)| (s, (p + location).to_f64()))
            })
    }

    // ── Действия ────────────────────────────────────────────────────────

    pub fn run(&mut self, action: Action) {
        match action {
            Action::Spawn(command) => {
                let mut process = Process::new("sh");
                process.arg("-c").arg(&command);
                self.spawn(process);
            }
            Action::Close => {
                let focused = self.workspaces[self.active].focused;
                if let Some(toplevel) = focused
                    .and_then(|id| self.windows.get(&id))
                    .and_then(|w| w.toplevel())
                {
                    toplevel.send_close();
                }
            }
            Action::Quit => self.loop_signal.stop(),
            Action::SwitchVt(vt) => self.change_vt(vt),
            Action::Workspace(index) => self.switch_workspace(index),
            Action::MoveToWorkspace(index) => self.move_to_workspace(index),
            Action::SetLayout(name) => self.set_layout(&name),
            Action::NextLayout => {
                let current = &self.workspaces[self.active].layout;
                let next = match self.cycle.iter().position(|n| n == current) {
                    Some(i) => self.cycle[(i + 1) % self.cycle.len()].clone(),
                    None => self.cycle[0].clone(),
                };
                self.set_layout(&next);
            }
            Action::Layout(command) => {
                let active = self.active;
                match self.with_workspace(active, |ws, env| ws.command(&command, env)) {
                    Response::Ignored => {
                        debug!(
                            "макет «{}» не знает {command:?}",
                            self.workspaces[active].layout
                        );
                    }
                    Response::Done => self.relayout(),
                    Response::Focus(id) => self.focus_window(Some(id)),
                }
            }
        }
    }

    /// Запустить программу в этом композиторе.
    pub fn spawn(&self, mut process: Process) {
        process
            .env("WAYLAND_DISPLAY", &self.socket_name)
            // С консоли сеанс записан как tty; Electron и Chromium по этой
            // переменной решают, Wayland у них или X11.
            .env("XDG_SESSION_TYPE", "wayland")
            // XWayland пока нет: X11-программы не должны уйти во внешний сеанс.
            .env_remove("DISPLAY")
            .stdin(Stdio::null());
        match process.spawn() {
            // Ждём в отдельном потоке, иначе завершившийся процесс останется зомби.
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(e) => warn!("не запустить {process:?}: {e}"),
        }
    }

    fn switch_workspace(&mut self, index: usize) {
        if index == self.active {
            return;
        }
        for id in &self.workspaces[self.active].windows {
            if let Some(window) = self.windows.get(id) {
                self.space.unmap_elem(window);
            }
        }
        self.active = index;
        info!("стол {} ({})", index + 1, self.workspaces[index].layout);
        self.focus_window(self.workspaces[index].focused);
    }

    fn move_to_workspace(&mut self, index: usize) {
        let active = self.active;
        let Some(id) = self.workspaces[active].focused else {
            return;
        };
        if index == active {
            return;
        }
        let info = self.info(id);
        self.with_workspace(active, |ws, env| ws.remove(id, env));
        self.with_workspace(index, |ws, env| ws.add(&info, env));
        if let Some(window) = self.windows.get(&id) {
            self.space.unmap_elem(window);
        }
        self.focus_window(self.workspaces[active].focused);
    }

    fn set_layout(&mut self, name: &str) {
        let active = self.active;
        let fresh = if self.workspaces[active].has_layout(name) {
            None
        } else {
            match self.registry.new_layout(name) {
                Ok(layout) => Some(layout),
                Err(e) => {
                    warn!("макет «{name}»: {e:#}");
                    return;
                }
            }
        };
        let infos: HashMap<WindowId, WindowInfo> = self.workspaces[active]
            .windows
            .iter()
            .map(|&id| (id, self.info(id)))
            .collect();
        let info = |id: WindowId| {
            infos
                .get(&id)
                .cloned()
                .unwrap_or_else(|| WindowInfo::new(id))
        };
        self.with_workspace(active, |ws, env| ws.switch(name, fresh, &info, env));
        info!("стол {}: макет {name}", active + 1);
        self.relayout();
    }
}

/// Сообщить окну размер и состояние из раскладки. Пока окно не получило
/// первый configure, всё копится и уйдёт с ним.
fn configure(window: &Window, placement: &Placement, activated: bool) {
    let Some(toplevel) = window.toplevel() else {
        return;
    };
    window.set_activated(activated);
    toplevel.with_pending_state(|state| {
        state.size = placement.size.map(|s| (s.w, s.h).into());
        // Окно в тайлинге: клиент не рисует тени и скругления по краям.
        for edge in [
            ToplevelState::TiledLeft,
            ToplevelState::TiledRight,
            ToplevelState::TiledTop,
            ToplevelState::TiledBottom,
        ] {
            if placement.size.is_some() {
                state.states.set(edge);
            } else {
                state.states.unset(edge);
            }
        }
    });
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}
