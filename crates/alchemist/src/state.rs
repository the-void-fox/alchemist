//! Состояние композитора и всё, что он делает с окнами.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    process::{Command as Process, Stdio},
    sync::Arc,
    time::{Duration, Instant},
};

use alchemist_api::{Command, Placement, Point, Rect, Response, Size, WindowId, WindowInfo};
use anyhow::{Result, anyhow};
use smithay::{
    desktop::{PopupManager, Space, Window, WindowSurfaceType},
    input::{
        Seat, SeatState,
        keyboard::{Keycode, XkbConfig},
        pointer::CursorImageStatus,
    },
    output::Output,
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
    animation::{AnimationConfig, Animator},
    backend::Backend,
    binds::{Action, Bind, Mods},
    config::InputConfig,
    monitors::Monitors,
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
    pub animations: AnimationConfig,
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
    pub monitors: Monitors,
    /// Стол в фокусе: тот, что на мониторе в фокусе.
    pub active: usize,
    pub animator: Animator,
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
            monitors: Monitors::default(),
            active: 0,
            animator: Animator::new(setup.animations),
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

    /// Часы анимаций.
    pub fn now(&self) -> Duration {
        self.start_time.elapsed()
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

    pub fn workspace_of(&self, id: WindowId) -> Option<usize> {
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
        let previous = self.geometries.insert(id, geometry);
        // Появляется с первой картинкой, а не с первым configure: до неё
        // показывать нечего.
        if previous.is_none_or(|g| g.size.is_empty()) && !geometry.size.is_empty() {
            self.animator.opened(id, self.now());
        }
        if self.animator.snapshots.contains_key(&id) && !geometry.size.is_empty() {
            // Окно убирало картинку, но не закрылось и снова видно.
            self.animator.snapshots.remove(&id);
        }
        if previous != Some(geometry) {
            self.relayout();
        }
    }

    /// Окно закрылось.
    pub fn window_destroyed(&mut self, id: WindowId) {
        // Картинку — пока окно ещё есть: она растает на его месте.
        if self.animator.wants_close()
            && let Some(ws) = self.workspace_of(id)
        {
            let snapshot = self
                .animator
                .snapshots
                .remove(&id)
                .or_else(|| self.snapshot(id));
            if let Some(snapshot) = snapshot {
                let now = self.now();
                self.animator.closed(snapshot, ws, now);
            }
        }
        self.animator.forget(id);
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
        } else {
            self.relayout();
        }
    }

    // ── Мониторы ────────────────────────────────────────────────────────

    /// Бэкенд включил монитор: он показывает первый стол, которого не видно
    /// на других.
    pub fn monitor_added(&mut self, output: &Output) {
        let Some(area) = self.output_area(output) else {
            return;
        };
        let name = output.name();
        match self.monitors.add(&name, area, self.workspaces.len()) {
            Some(ws) => {
                info!("{name}: стол {}", ws + 1);
                // Первый монитор — сразу в фокусе.
                if self.monitors.iter().count() == 1 {
                    self.monitors.focus(0);
                    self.active = ws;
                }
            }
            None => warn!("{name}: свободных столов нет, монитор останется пустым"),
        }
        self.relayout();
    }

    /// Монитор отключили. Его стол не виден, пока его не откроют на другом.
    pub fn monitor_removed(&mut self, output: &Output) {
        let Some(ws) = self.monitors.remove(&output.name()) else {
            return;
        };
        self.hide_workspace(ws);
        if let Some(monitor) = self.monitors.focused() {
            self.active = monitor.workspace;
        }
        self.focus_window(self.workspaces[self.active].focused);
    }

    /// У монитора сменился режим, масштаб или место.
    pub fn monitor_changed(&mut self, output: &Output) {
        if let Some(area) = self.output_area(output) {
            self.monitors.set_area(&output.name(), area);
        }
        self.relayout();
    }

    fn output_area(&self, output: &Output) -> Option<Rect> {
        let g = self.space.output_geometry(output)?;
        Some(Rect::new(g.loc.x, g.loc.y, g.size.w, g.size.h))
    }

    /// Где раскладывается стол: на своём мониторе, а если его не видно — на
    /// мониторе в фокусе (там он откроется).
    pub fn workspace_area(&self, ws: usize) -> Option<Rect> {
        self.monitors
            .of_workspace(ws)
            .and_then(|i| self.monitors.get(i))
            .or(self.monitors.focused())
            .map(|m| m.area)
    }

    /// Стол, который показывает монитор, и место монитора.
    pub fn output_workspace(&self, output: &Output) -> Option<(usize, Rect)> {
        self.monitors
            .by_name(&output.name())
            .map(|m| (m.workspace, m.area))
    }

    /// Окна стола на экране, снизу вверх. Окно рисуется и ловит мышь только на
    /// мониторе своего стола, даже если заехало за его край.
    pub fn shown_windows(&self, ws: usize) -> impl DoubleEndedIterator<Item = &Window> {
        let members = &self.workspaces[ws].windows;
        self.space
            .elements()
            .filter(move |w| Self::window_id(w).is_some_and(|id| members.contains(&id)))
    }

    fn hide_workspace(&mut self, ws: usize) {
        for id in &self.workspaces[ws].windows {
            if let Some(window) = self.windows.get(id) {
                self.space.unmap_elem(window);
            }
        }
    }

    fn focus_monitor(&mut self, index: usize) {
        self.monitors.focus(index);
        if let Some(monitor) = self.monitors.focused() {
            self.active = monitor.workspace;
        }
        self.focus_window(self.workspaces[self.active].focused);
    }

    /// Точка на каком-нибудь мониторе, ближайшая к `pos`: курсор не уходит
    /// за края экранов.
    pub fn clamp_to_outputs(&self, pos: LogicalPoint<f64, Logical>) -> LogicalPoint<f64, Logical> {
        let mut best: Option<(f64, LogicalPoint<f64, Logical>)> = None;
        for monitor in self.monitors.iter() {
            let a = monitor.area;
            // Правый и нижний край — уже за монитором.
            let x = pos.x.clamp(a.x as f64, (a.x + a.w) as f64 - 1.0);
            let y = pos.y.clamp(a.y as f64, (a.y + a.h) as f64 - 1.0);
            let distance = (x - pos.x).powi(2) + (y - pos.y).powi(2);
            if best.is_none_or(|(d, _)| distance < d) {
                best = Some((distance, (x, y).into()));
            }
        }
        best.map_or(pos, |(_, p)| p)
    }

    // ── Раскладка ───────────────────────────────────────────────────────

    /// Стол `index` вместе с тем, что его макету нужно знать. Поля берутся по
    /// отдельности, поэтому стол можно менять, пока макет смотрит на окна.
    fn with_workspace<R>(&mut self, index: usize, f: impl FnOnce(&mut Workspace, &Env) -> R) -> R {
        let area = self
            .workspace_area(index)
            .map_or(Rect::default(), |a| Rect::new(0, 0, a.w, a.h));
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

    /// Разложить столы на всех мониторах.
    pub fn relayout(&mut self) {
        let shown: Vec<(usize, Rect)> = self
            .monitors
            .iter()
            .map(|m| (m.workspace, m.area))
            .collect();
        for (ws, area) in shown {
            self.arrange(ws, area);
        }
        self.queue_redraw();
    }

    /// Спросить макет стола, где стоят окна, и поставить их на монитор `area`.
    fn arrange(&mut self, ws: usize, area: Rect) {
        let placements = self.with_workspace(ws, |w, env| w.arrange(env));
        let focused = self.workspaces[ws].focused;
        trace!(ws = ws + 1, layout = %self.workspaces[ws].layout, ?focused, ?placements, "раскладка");

        let shown: HashSet<WindowId> = placements.iter().map(|p| p.id).collect();
        for id in &self.workspaces[ws].windows {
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
            // Активно только окно с фокусом клавиатуры.
            let activated = ws == self.active && focused == Some(placement.id);
            configure(window, &placement, activated);
            // Макет ставит само окно, а у Space — его поверхность вместе с
            // тенями, которые рисует клиент.
            let shadow = window.geometry().loc;
            let loc = LogicalPoint::from((
                area.x + placement.loc.x - shadow.x,
                area.y + placement.loc.y - shadow.y,
            ));
            // Было на экране и макет его переставил — пусть едет, а не
            // прыгает. Сравниваются места из макета: отступ под тень клиент
            // сообщает только с первой картинкой, и от него окно не едет.
            let target = (
                (area.x + placement.loc.x) as f64,
                (area.y + placement.loc.y) as f64,
            );
            let shown = self.space.element_location(window).is_some();
            let now = self.now();
            self.animator.place(placement.id, target, shown, now);
            self.space.map_element(window.clone(), loc, false);
        }
    }

    /// Где окно стоит по ответу макета; `None` — макет его не показывает.
    fn placement_of(&mut self, ws: usize, id: Option<WindowId>) -> Option<Placement> {
        let id = id?;
        let placements = self.with_workspace(ws, |w, env| w.arrange(env));
        placements.into_iter().find(|p| p.id == id)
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

    /// Левый верхний угол окна на его мониторе, как его видит макет.
    pub fn window_loc(&self, window: &Window) -> Option<Point> {
        let id = Self::window_id(window)?;
        let area = self.workspace_area(self.workspace_of(id)?)?;
        let loc = self.space.element_location(window)? + window.geometry().loc;
        Some(Point::new(loc.x - area.x, loc.y - area.y))
    }

    /// Окно тащат мышью. `false` — макет так не умеет.
    pub fn drag_window(&mut self, id: WindowId, to: Point) -> bool {
        let Some(ws) = self.workspace_of(id) else {
            return false;
        };
        let moved = self.with_workspace(ws, |w, env| w.drag(id, to, env));
        if moved {
            self.relayout();
            // Окно — под курсором, без догоняния.
            self.animator.stop_move(id);
        }
        moved
    }

    /// Окно отпустили. Курсор на другом мониторе — окно переезжает на его
    /// стол и встаёт там, где его бросили.
    pub fn drop_window(&mut self, id: WindowId) {
        let pointer = self.seat.get_pointer().unwrap().current_location();
        let Some(target) = self.monitors.at(pointer.x, pointer.y) else {
            return;
        };
        let (Some(from), Some(monitor)) = (self.workspace_of(id), self.monitors.get(target)) else {
            return;
        };
        let (to, area) = (monitor.workspace, monitor.area);
        let Some(window) = self.windows.get(&id) else {
            return;
        };
        let Some(at) = self.space.element_location(window) else {
            return;
        };
        if to == from {
            return;
        }
        let at = at + window.geometry().loc;
        let info = self.info(id);
        self.with_workspace(from, |ws, env| ws.remove(id, env));
        self.with_workspace(to, |ws, env| {
            ws.add(&info, env);
            ws.drag(id, Point::new(at.x - area.x, at.y - area.y), env);
        });
        self.focus_monitor(target);
    }

    /// Окно под точкой — только на столе монитора, где точка.
    pub fn window_under(&self, pos: LogicalPoint<f64, Logical>) -> Option<Window> {
        let monitor = self.monitors.get(self.monitors.at(pos.x, pos.y)?)?;
        self.shown_windows(monitor.workspace)
            .rev()
            .find(|w| {
                self.space.element_location(w).is_some_and(|loc| {
                    w.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL)
                        .is_some()
                })
            })
            .cloned()
    }

    pub fn surface_under(
        &self,
        pos: LogicalPoint<f64, Logical>,
    ) -> Option<(WlSurface, LogicalPoint<f64, Logical>)> {
        let monitor = self.monitors.get(self.monitors.at(pos.x, pos.y)?)?;
        self.shown_windows(monitor.workspace).rev().find_map(|w| {
            let loc = self.space.element_location(w)?;
            w.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL)
                .map(|(s, p)| (s, (p + loc).to_f64()))
        })
    }

    /// Нажали на монитор: фокус ему, даже если окон под курсором нет.
    pub fn focus_monitor_at(&mut self, pos: LogicalPoint<f64, Logical>) {
        if let Some(index) = self.monitors.at(pos.x, pos.y)
            && Some(index) != self.monitors.focused_index()
        {
            self.focus_monitor(index);
        }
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
            Action::Layout(command) => self.layout_command(command),
        }
    }

    /// Команда макету. Фокус или окно упёрлись в край стола — дальше идёт
    /// соседний монитор.
    fn layout_command(&mut self, command: Command) {
        let active = self.active;
        let focused = self.workspaces[active].focused;
        let before = match command {
            Command::Move(_) => self.placement_of(active, focused),
            _ => None,
        };
        let response = self.with_workspace(active, |ws, env| ws.command(&command, env));
        match (&command, response) {
            (Command::Focus(dir), response) if !matches!(response, Response::Focus(id) if Some(id) != focused) => {
                match self.monitors.neighbor(*dir) {
                    Some(monitor) => self.focus_monitor(monitor),
                    None => self.relayout(),
                }
            }
            (Command::Move(dir), Response::Done)
                if before.is_some() && self.placement_of(active, focused) == before =>
            {
                if let (Some(id), Some(monitor)) = (focused, self.monitors.neighbor(*dir)) {
                    self.move_to_monitor(id, monitor);
                }
            }
            (_, Response::Ignored) => {
                debug!(
                    "макет «{}» не знает {command:?}",
                    self.workspaces[active].layout
                );
            }
            (_, Response::Done) => self.relayout(),
            (_, Response::Focus(id)) => self.focus_window(Some(id)),
        }
    }

    /// Окно — на стол другого монитора, фокус — за ним.
    fn move_to_monitor(&mut self, id: WindowId, monitor: usize) {
        let (Some(from), Some(to)) = (
            self.workspace_of(id),
            self.monitors.get(monitor).map(|m| m.workspace),
        ) else {
            return;
        };
        let info = self.info(id);
        self.with_workspace(from, |ws, env| ws.remove(id, env));
        self.with_workspace(to, |ws, env| ws.add(&info, env));
        self.focus_monitor(monitor);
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

    /// Открыть стол: виден на другом мониторе — фокус туда, нет — показать
    /// его на мониторе в фокусе.
    fn switch_workspace(&mut self, index: usize) {
        if index == self.active {
            return;
        }
        if let Some(hidden) = self.monitors.show(index) {
            self.slide(hidden, index);
            self.hide_workspace(hidden);
        }
        self.active = index;
        info!("стол {} ({})", index + 1, self.workspaces[index].layout);
        self.focus_window(self.workspaces[index].focused);
    }

    /// Монитор показывал стол `from`, теперь `to`: старый уезжает, новый
    /// въезжает. Окна старого запоминаются до того, как их уберут.
    fn slide(&mut self, from: usize, to: usize) {
        let Some(monitor) = self
            .monitors
            .of_workspace(to)
            .and_then(|i| self.monitors.get(i))
        else {
            return;
        };
        let name = monitor.name.clone();
        let leaving = self
            .shown_windows(from)
            .filter_map(|w| Some((w.clone(), self.space.element_location(w)?)))
            .collect();
        let direction = if to > from { 1.0 } else { -1.0 };
        let now = self.now();
        self.animator.switched(&name, leaving, direction, now);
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
        // Стол виден на другом мониторе — окно появится там при раскладке.
        if self.monitors.of_workspace(index).is_none()
            && let Some(window) = self.windows.get(&id)
        {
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
