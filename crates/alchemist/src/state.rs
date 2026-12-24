//! Состояние композитора и всё, что он делает с окнами.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ffi::OsString,
    process::{Command as Process, Stdio},
    sync::{Arc, RwLock},
    time::{Duration, Instant},
};

use alchemist_api::{
    Command, Edges, Place, Placement, Point, Rect, Response, Size, WindowId, WindowInfo,
};
use anyhow::{Result, anyhow};
use smithay::{
    backend::renderer::element::solid::SolidColorBuffer,
    desktop::{PopupManager, Space, Window, WindowSurfaceType, layer_map_for_output},
    input::{
        Seat, SeatState,
        keyboard::{Keycode, XkbConfig},
        pointer::CursorImageStatus,
    },
    output::Output,
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, LoopSignal, Mode, PostAction,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        wayland_protocols::xdg::shell::server::xdg_toplevel::State as ToplevelState,
        wayland_server::{
            Display, DisplayHandle,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_shm, wl_surface::WlSurface},
        },
    },
    utils::{Logical, Point as LogicalPoint, Rectangle, SERIAL_COUNTER},
    wayland::{
        compositor::{CompositorClientState, CompositorState, with_states},
        dmabuf::DmabufState,
        output::OutputManagerState,
        selection::data_device::DataDeviceState,
        shell::xdg::SurfaceCachedState,
        shell::{
            wlr_layer::{Layer, WlrLayerShellState},
            xdg::{XdgShellState, XdgToplevelSurfaceData, decoration::XdgDecorationState},
        },
        shm::ShmState,
        socket::ListeningSocketSource,
    },
};
use tracing::{debug, info, trace, warn};

#[cfg(feature = "session-lock")]
use crate::handlers::session_lock::{Lock, LockSurfaces};
#[cfg(feature = "screencopy")]
use crate::screencopy::Screencopy;
use crate::{
    animation::{AnimationConfig, Animator},
    backend::Backend,
    binds,
    binds::{Action, Binds, Mods, Target},
    config::{
        self, Decorations, InputConfig, OutputConfig, PointerConfig, RenderConfig, WorkspacesConfig,
    },
    handlers::xdg_shell::PopupGrabState,
    ipc::{self, Ipc},
    monitors::{Monitor, Monitors},
    permissions::{self, Identity, PermissionsConfig},
    plugins::{self, Layouts, Registry},
    rules::Rules,
    session,
    workspace::{Cover, Env, Kind, Workspace},
    xwayland::Xwayland,
};
#[cfg(feature = "cursor-shape")]
use smithay::wayland::cursor_shape::CursorShapeManagerState;
#[cfg(feature = "syncobj")]
use smithay::wayland::drm_syncobj::DrmSyncobjState;
#[cfg(feature = "shortcuts-inhibit")]
use smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitState;
#[cfg(feature = "primary-selection")]
use smithay::wayland::selection::primary_selection::PrimarySelectionState;
#[cfg(feature = "data-control")]
use smithay::wayland::selection::{ext_data_control, wlr_data_control};
#[cfg(feature = "session-lock")]
use smithay::wayland::session_lock::SessionLockManagerState;
#[cfg(feature = "viewporter")]
use smithay::wayland::viewporter::ViewporterState;
#[cfg(feature = "xdg-activation")]
use smithay::wayland::xdg_activation::XdgActivationState;
#[cfg(feature = "idle-protocol")]
use smithay::wayland::{idle_inhibit::IdleInhibitManagerState, idle_notify::IdleNotifierState};
#[cfg(feature = "pointer-extras")]
use smithay::wayland::{
    pointer_constraints::PointerConstraintsState, relative_pointer::RelativePointerManagerState,
};
#[cfg(feature = "presentation")]
use smithay::{
    utils::{ClockSource, Monotonic},
    wayland::presentation::PresentationState,
};

/// Таблицы конфига, которые применяются на ходу.
const LIVE: [&str; 9] = [
    "animations",
    "binds",
    "input",
    "modes",
    "outputs",
    "permissions",
    "render",
    "rules",
    "workspaces",
];

/// Сколько ждать отключённый монитор, прежде чем отдать его окна соседу.
/// Засыпая, мониторы пропадают на секунду-другую и возвращаются: за это
/// время окна никуда не переезжают и стоят, как стояли.
const DEPARTURE_GRACE: Duration = Duration::from_secs(10);

/// Полоса снаружи окна, за которую его тянут мышью, в пикселях.
const EDGE_BAND: i32 = 10;

/// Рабочих столов — по цифрам на клавиатуре.
pub const WORKSPACES: usize = 9;

/// Раскладка из `[input]`.
fn xkb_config(input: &InputConfig) -> XkbConfig<'_> {
    XkbConfig {
        layout: &input.xkb_layout,
        variant: &input.xkb_variant,
        options: input.xkb_options.clone(),
        ..XkbConfig::default()
    }
}

/// Что композитор берёт из конфига.
pub struct Setup {
    pub registry: Registry,
    pub layouts: Layouts,
    pub binds: Binds,
    /// Что значит «Mod».
    pub modkey: Mods,
    pub input: InputConfig,
    pub outputs: BTreeMap<String, OutputConfig>,
    pub animations: AnimationConfig,
    pub decorations: Decorations,
    pub rules: Rules,
    pub permissions: PermissionsConfig,
    pub workspaces: WorkspacesConfig,
    pub render: RenderConfig,
    /// Дополнения включённых плагинов.
    pub extensions: Vec<plugins::Loaded>,
    /// Откуда конфиг и таблица, из которой он разобран.
    pub source: config::Source,
    pub table: toml::Table,
    /// Внутри другого композитора: Mod по умолчанию — Alt.
    pub nested: bool,
}

pub struct Alchemist {
    pub start_time: Instant,
    pub socket_name: OsString,
    pub display_handle: DisplayHandle,
    pub loop_handle: LoopHandle<'static, Self>,
    pub loop_signal: LoopSignal,
    /// Команды, ответа которых ждут дополнения.
    pub runs: crate::runs::Runs,
    pub last_run: u64,

    pub space: Space<Window>,
    pub popups: PopupManager,
    /// Меню с захватом (xdg_popup.grab): мышь и клавиатура — ему, щелчок
    /// мимо закрывает. Последнее из вложенных: у всех цепочка одна.
    pub popup_grab: Option<PopupGrabState>,
    pub compositor_state: CompositorState,
    pub xdg_shell_state: XdgShellState,
    pub shm_state: ShmState,
    /// Не читается, но держит живыми глобалы wl_output и xdg-output.
    pub _output_manager_state: OutputManagerState,
    pub seat_state: SeatState<Self>,
    pub data_device_state: DataDeviceState,
    pub seat: Seat<Self>,
    pub dmabuf_state: DmabufState,
    /// Явная синхронизация: есть только на мониторах (udev) и если драйвер
    /// её умеет.
    #[cfg(feature = "syncobj")]
    pub syncobj_state: Option<DrmSyncobjState>,
    /// Не читается, но держит живым глобал wp_presentation: программы
    /// узнают, когда их кадр показан на самом деле.
    #[cfg(feature = "presentation")]
    pub _presentation_state: PresentationState,
    /// Как кадры попадают на монитор, `[render]`.
    pub render: RenderConfig,
    /// Таймер кадров для невидимых окон уже стоит (`hidden_frames_soon`).
    pub hidden_frames_armed: bool,
    pub layer_shell_state: WlrLayerShellState,
    pub _xdg_decoration_state: XdgDecorationState,
    #[cfg(feature = "cursor-shape")]
    pub _cursor_shape_state: CursorShapeManagerState,
    /// Слой, забравший клавиатуру целиком (лаунчер): пока он есть, окна её
    /// не получают.
    pub exclusive_layer: Option<WlSurface>,
    pub decorations: Decorations,
    #[cfg(feature = "session-lock")]
    pub session_lock_state: SessionLockManagerState,
    /// Сеанс заблокирован (или блокируется).
    #[cfg(feature = "session-lock")]
    pub lock: Option<Lock>,
    #[cfg(feature = "session-lock")]
    pub lock_surfaces: LockSurfaces,
    #[cfg(feature = "idle-protocol")]
    pub idle_notifier_state: IdleNotifierState<Self>,
    #[cfg(feature = "idle-protocol")]
    pub _idle_inhibit_state: IdleInhibitManagerState,
    /// Поверхности, которые просят не засыпать (видео, звонок).
    #[cfg(feature = "idle-protocol")]
    pub inhibitors: HashSet<WlSurface>,
    /// Когда человек в последний раз что-то делал (idle.rs).
    pub last_input: Instant,
    /// Мониторы погашены до первого ввода.
    pub screen_off: bool,
    /// Когда дополнениям в последний раз сказали о вводе.
    pub told_input: Instant,
    #[cfg(feature = "xdg-activation")]
    pub xdg_activation_state: XdgActivationState,
    #[cfg(feature = "primary-selection")]
    pub primary_selection_state: PrimarySelectionState,
    /// Буфер обмена без фокуса — для менеджеров истории; кому можно,
    /// решает `permissions`.
    #[cfg(feature = "data-control")]
    pub wlr_data_control_state: wlr_data_control::DataControlState,
    #[cfg(feature = "data-control")]
    pub ext_data_control_state: ext_data_control::DataControlState,
    pub permissions: permissions::Shared,
    /// Программа в фокусе может забрать сочетания себе (shortcuts.rs).
    #[cfg(feature = "shortcuts-inhibit")]
    pub keyboard_shortcuts_inhibit_state: KeyboardShortcutsInhibitState,
    #[cfg(feature = "viewporter")]
    pub _viewporter_state: ViewporterState,
    #[cfg(feature = "pointer-extras")]
    pub _pointer_constraints_state: PointerConstraintsState,
    #[cfg(feature = "pointer-extras")]
    pub _relative_pointer_state: RelativePointerManagerState,
    /// X-дисплей для X11-программ, если есть satellite.
    pub xwayland: Option<Xwayland>,
    /// Снимки экрана, ждущие кадра.
    #[cfg(feature = "screencopy")]
    pub screencopy: Screencopy,
    /// Сокет для скриптов и панели.
    pub ipc: Option<Ipc>,
    /// Настройки мышей и тачпадов: применяются, когда устройство появляется.
    pub mouse: PointerConfig,
    pub touchpad: PointerConfig,
    /// `[outputs]`: по разъёму или модели.
    pub outputs: BTreeMap<String, OutputConfig>,
    /// Вывод на экран. Появляется сразу после `Alchemist::new`.
    pub backend: Option<Backend>,
    /// Окно, которое сейчас тащат мышью: сменили стол — оно едет следом.
    pub dragged: Option<WindowId>,
    /// Что программа под курсором просит рисовать вместо стрелки.
    pub cursor_status: CursorImageStatus,
    /// Что программа тащит под курсором: файл, вкладку, текст.
    pub dnd_icon: Option<crate::handlers::DndIcon>,

    pub registry: Registry,
    pub cycle: Vec<String>,
    pub binds: Binds,
    pub modkey: Mods,
    /// Режим клавиш из `[modes]`; `None` — обычные сочетания.
    pub mode: Option<String>,
    /// Клавиши, чьё нажатие ушло в сочетание: их отпускание клиенту тоже не
    /// нужно, он не видел нажатия.
    pub suppressed: HashSet<Keycode>,
    /// Зажатые сочетания: на отпускание, повтор, одиночный модификатор.
    pub held: crate::shortcuts::Held,
    /// Виды дополнений на этот кадр (views.rs).
    pub views: crate::views::Views,
    /// Украшения окон на этот кадр (decor.rs) и место под них.
    pub ornaments: HashMap<WindowId, Vec<crate::decor::Part>>,
    /// Украшения ещё движутся: нужен следующий кадр.
    pub ornaments_move: bool,
    pub insets: alchemist_api::Insets,
    /// Дополнение, взявшее клавиатуру и мышь себе.
    pub grab: Option<&'static str>,
    /// Окна по тому, как давно у них был фокус: сначала последнее.
    pub focus_history: Vec<WindowId>,

    pub windows: HashMap<WindowId, Window>,
    /// Геометрия окна при последней раскладке: изменилась — раскладываем заново.
    geometries: HashMap<WindowId, Rectangle<i32, Logical>>,
    /// Правила окон из конфига.
    rules: Rules,
    /// Стрелку размера у края окна поставили мы: курсор ушёл — вернуть.
    pub edge_hover: bool,
    /// Слои конфига; поменялся какой-то — применить на ходу.
    pub config_source: config::Source,
    config_table: toml::Table,
    nested: bool,
    /// Окно попросило весь экран (или развернуться) раньше, чем появилось
    /// на столе: так открываются игры и плееры.
    wanted_cover: HashMap<WindowId, Cover>,
    next_window: u64,
    /// Столы всех мониторов. У монитора свои девять (см. `monitors`).
    pub workspaces: Vec<Workspace>,
    /// Макет нового стола по его номеру.
    pub(crate) workspace_layouts: Vec<String>,
    /// Чьи столы: имя монитора → его столы. Вернувшийся монитор получает свои.
    homes: HashMap<String, Vec<usize>>,
    /// Отключённые мониторы, чьи окна ещё ждут их на своих столах, и номер
    /// отключения: таймер отключения, после которого монитор вернулся и
    /// пропал снова, своё время уже не отсчитывает.
    departed: HashMap<String, (Monitor, u64)>,
    departures: u64,
    pub monitors: Monitors,
    /// Фокус окну под курсором.
    focus_follows_mouse: bool,
    /// Когда курсор прячется (cursor.rs).
    #[cfg_attr(not(feature = "cursor-hide"), allow(dead_code))]
    pub hiding: crate::cursor::Hiding,
    workspace_config: WorkspacesConfig,
    /// Дополнения: спецстолы, закреплённые окна (extensions.rs).
    pub extensions: Vec<plugins::Loaded>,
    /// Чьё дополнение сейчас работает: его таймеры — ему.
    pub calling: Option<&'static str>,
    /// Номер создания того дополнения (`Loaded::generation`).
    pub calling_generation: u64,
    /// Метки окон от дополнений, для `alchemist msg`.
    pub marks: HashMap<WindowId, BTreeSet<String>>,
    /// Пока сменяется стол: окна, которые перенесли дополнения.
    pub still: Option<HashSet<WindowId>>,
    /// Затемнение открытого стола под столом поверх, по имени монитора.
    pub dims: HashMap<String, SolidColorBuffer>,
    /// Полоски вкладок над окнами-вкладками и цвета их отрезков (tabs.rs).
    #[cfg(feature = "tabs")]
    pub tabs: HashMap<WindowId, crate::tabs::Tabs>,
    #[cfg(feature = "tabs")]
    pub tab_colors: HashMap<WindowId, SolidColorBuffer>,
    /// Куда встанет окно, которое тащат: монитор и прямоугольник.
    pub drop_hint: Option<(String, Rect)>,
    pub hint_buffer: SolidColorBuffer,
    /// `[layout] default`: макет новых столов дополнений.
    pub default_layout: String,
    /// Стол в фокусе: тот, что на мониторе в фокусе.
    pub active: usize,
    pub animator: Animator,
    pub effects: crate::effects::Effects,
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
        // К обязательным ARGB и XRGB — с другим порядком каналов: в таком
        // буфере снимки экрана читаются с видеокарты без перестановки.
        let shm_state = ShmState::new::<Self>(
            &dh,
            vec![wl_shm::Format::Abgr8888, wl_shm::Format::Xbgr8888],
        );
        let output_manager_state = OutputManagerState::new_with_xdg_output::<Self>(&dh);
        let data_device_state = DataDeviceState::new::<Self>(&dh);
        let layer_shell_state = WlrLayerShellState::new::<Self>(&dh);
        let xdg_decoration_state = XdgDecorationState::new::<Self>(&dh);
        #[cfg(feature = "cursor-shape")]
        let cursor_shape_state = CursorShapeManagerState::new::<Self>(&dh);
        #[cfg(feature = "session-lock")]
        let session_lock_state = SessionLockManagerState::new::<Self, _>(&dh, |_| true);
        #[cfg(feature = "idle-protocol")]
        let idle_notifier_state = IdleNotifierState::new(&dh, event_loop.handle());
        #[cfg(feature = "idle-protocol")]
        let idle_inhibit_state = IdleInhibitManagerState::new::<Self>(&dh);
        #[cfg(feature = "xdg-activation")]
        let xdg_activation_state = XdgActivationState::new::<Self>(&dh);
        #[cfg(feature = "primary-selection")]
        let primary_selection_state = PrimarySelectionState::new::<Self>(&dh);
        // Без фичи data-control отдаёт только обычный буфер.
        #[cfg(all(feature = "data-control", feature = "primary-selection"))]
        let primary = Some(&primary_selection_state);
        #[cfg(all(feature = "data-control", not(feature = "primary-selection")))]
        let primary = None;
        let permissions: permissions::Shared = Arc::new(RwLock::new(setup.permissions));
        #[cfg(feature = "data-control")]
        let wlr_data_control_state = wlr_data_control::DataControlState::new::<Self, _>(
            &dh,
            primary,
            permissions::clipboard_filter(permissions.clone()),
        );
        #[cfg(feature = "data-control")]
        let ext_data_control_state = ext_data_control::DataControlState::new::<Self, _>(
            &dh,
            primary,
            permissions::clipboard_filter(permissions.clone()),
        );
        #[cfg(feature = "shortcuts-inhibit")]
        let keyboard_shortcuts_inhibit_state = KeyboardShortcutsInhibitState::new::<Self>(&dh);
        #[cfg(feature = "viewporter")]
        let viewporter_state = ViewporterState::new::<Self>(&dh);
        #[cfg(feature = "pointer-extras")]
        let pointer_constraints_state = PointerConstraintsState::new::<Self>(&dh);
        #[cfg(feature = "pointer-extras")]
        let relative_pointer_state = RelativePointerManagerState::new::<Self>(&dh);
        #[cfg(feature = "screencopy")]
        let screencopy = Screencopy::new(&dh, permissions.clone());
        // Время показа кадров — по тем же часам, что у DRM.
        #[cfg(feature = "presentation")]
        let presentation_state = PresentationState::new::<Self>(&dh, Monotonic::ID as u32);
        let mut seat_state = SeatState::new();

        let mut seat: Seat<Self> = seat_state.new_wl_seat(&dh, "seat0");
        let input = &setup.input;
        let (delay, rate) = (input.repeat_delay, input.repeat_rate);
        if let Err(e) = seat.add_keyboard(xkb_config(input), delay, rate) {
            // Опечатка в раскладке не должна оставить без сеанса.
            warn!("раскладка из [input] не принята, беру обычную: {e:?}");
            seat.add_keyboard(XkbConfig::default(), delay, rate)
                .map_err(|e| anyhow!("раскладка клавиатуры: {e:?}"))?;
        }
        seat.add_pointer();

        // Столы первого монитора. Заодно проверка, что макеты из конфига
        // создаются: дальше для новых мониторов они создадутся так же.
        let workspaces = setup
            .layouts
            .workspaces
            .iter()
            .map(|name| Ok(Workspace::new(name, setup.registry.new_layout(name)?)))
            .collect::<Result<Vec<_>>>()?;
        let focus_follows_mouse = setup.input.focus_follows_mouse;
        let hiding = crate::cursor::Hiding::new(&setup.input);

        let socket_name = Self::listen(display, event_loop)?;

        Ok(Self {
            start_time: Instant::now(),
            socket_name,
            display_handle: dh,
            loop_handle: event_loop.handle(),
            loop_signal: event_loop.get_signal(),
            runs: Default::default(),
            last_run: 0,
            space: Space::default(),
            popups: PopupManager::default(),
            popup_grab: None,
            compositor_state,
            xdg_shell_state,
            shm_state,
            _output_manager_state: output_manager_state,
            seat_state,
            data_device_state,
            seat,
            dmabuf_state: DmabufState::new(),
            #[cfg(feature = "syncobj")]
            syncobj_state: None,
            #[cfg(feature = "presentation")]
            _presentation_state: presentation_state,
            render: setup.render,
            hidden_frames_armed: false,
            layer_shell_state,
            _xdg_decoration_state: xdg_decoration_state,
            #[cfg(feature = "cursor-shape")]
            _cursor_shape_state: cursor_shape_state,
            exclusive_layer: None,
            decorations: setup.decorations,
            #[cfg(feature = "session-lock")]
            session_lock_state,
            #[cfg(feature = "session-lock")]
            lock: None,
            #[cfg(feature = "session-lock")]
            lock_surfaces: LockSurfaces::new(),
            #[cfg(feature = "idle-protocol")]
            idle_notifier_state,
            #[cfg(feature = "idle-protocol")]
            _idle_inhibit_state: idle_inhibit_state,
            #[cfg(feature = "idle-protocol")]
            inhibitors: HashSet::new(),
            last_input: Instant::now(),
            screen_off: false,
            told_input: Instant::now(),
            #[cfg(feature = "xdg-activation")]
            xdg_activation_state,
            #[cfg(feature = "primary-selection")]
            primary_selection_state,
            #[cfg(feature = "data-control")]
            wlr_data_control_state,
            #[cfg(feature = "data-control")]
            ext_data_control_state,
            permissions,
            #[cfg(feature = "shortcuts-inhibit")]
            keyboard_shortcuts_inhibit_state,
            #[cfg(feature = "viewporter")]
            _viewporter_state: viewporter_state,
            #[cfg(feature = "pointer-extras")]
            _pointer_constraints_state: pointer_constraints_state,
            #[cfg(feature = "pointer-extras")]
            _relative_pointer_state: relative_pointer_state,
            xwayland: None,
            #[cfg(feature = "screencopy")]
            screencopy,
            ipc: None,
            mouse: setup.input.mouse.clone(),
            outputs: setup.outputs,
            touchpad: setup.input.touchpad.clone(),
            backend: None,
            dragged: None,
            cursor_status: CursorImageStatus::default_named(),
            dnd_icon: None,
            registry: setup.registry,
            workspace_layouts: setup.layouts.workspaces,
            homes: HashMap::new(),
            departed: HashMap::new(),
            departures: 0,
            focus_follows_mouse,
            hiding,
            workspace_config: setup.workspaces,
            extensions: setup.extensions,
            calling: None,
            calling_generation: 0,
            marks: HashMap::new(),
            still: None,
            dims: HashMap::new(),
            #[cfg(feature = "tabs")]
            tabs: HashMap::new(),
            #[cfg(feature = "tabs")]
            tab_colors: HashMap::new(),
            drop_hint: None,
            hint_buffer: SolidColorBuffer::default(),
            default_layout: setup.layouts.default,
            cycle: setup.layouts.cycle,
            binds: setup.binds,
            modkey: setup.modkey,
            mode: None,
            suppressed: HashSet::new(),
            held: crate::shortcuts::Held {
                repeat_info: (setup.input.repeat_delay, setup.input.repeat_rate),
                ..Default::default()
            },
            views: Default::default(),
            ornaments: HashMap::new(),
            ornaments_move: false,
            insets: Default::default(),
            grab: None,
            focus_history: Vec::new(),
            windows: HashMap::new(),
            geometries: HashMap::new(),
            rules: setup.rules,
            config_source: setup.source,
            config_table: setup.table,
            nested: setup.nested,
            edge_hover: false,
            wanted_cover: HashMap::new(),
            next_window: 1,
            workspaces,
            monitors: Monitors::default(),
            active: 0,
            animator: Animator::new(setup.animations),
            effects: Default::default(),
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
                let dh = &mut state.display_handle;
                match dh.insert_client(stream, Arc::new(ClientState::default())) {
                    Ok(client) => {
                        if let Some(data) = client.get_data::<ClientState>() {
                            data.identity.learn(&client, dh);
                        }
                    }
                    Err(e) => warn!("клиент не подключился: {e}"),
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

    pub fn info(&self, id: WindowId) -> WindowInfo {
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
                self.place_new_window(id, window);
            }
            toplevel.send_configure();
            return;
        }
        let geometry = window.geometry();
        let previous = self.geometries.insert(id, geometry);
        // Появляется с первой картинкой, а не с первым configure: до неё
        // показывать нечего.
        if previous.is_none_or(|g| g.size.is_empty())
            && !geometry.size.is_empty()
            && !self.effect_window_opened(id)
        {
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

    /// Куда ставить новое окно и каким: правила, потом сами окна — диалоги
    /// (у окна есть родитель) и окна неизменного размера плавают. Плавающее
    /// встаёт, где велит дополнение (память окон), иначе — где велит правило.
    fn place_new_window(&mut self, id: WindowId, window: &Window) {
        let info = self.info(id);
        let decision = self.rules.decide(&info);
        // Дополнения: на какой стол (спецстол), плавать ли (закреплённое) и
        // где (память окон).
        let opened = self.ext_window_opened(&info, &decision.extra);
        let floating = opened
            .floating
            .or(decision.floating)
            .unwrap_or_else(|| wants_to_float(window));
        let mut place = decision.fields.place();
        if floating && let Some(given) = opened.place {
            // Размера не дали — какой велит правило.
            let size = if given.size == Size::default() {
                place.size
            } else {
                given.size
            };
            place = Place { size, ..given };
        }
        let cover = match decision.cover {
            Some(cover) => cover,
            None => self.wanted_cover.remove(&id),
        };
        self.wanted_cover.remove(&id);
        let monitor = decision
            .monitor
            .as_deref()
            .and_then(|name| self.monitors.by_name(name))
            .or(self.monitors.focused());
        // Без правила — на верхний стол монитора: показан спецстол — на него.
        let ws = monitor
            .map(|m| match decision.workspace {
                Some(n) => m.workspaces.get(n).copied().unwrap_or(m.workspace()),
                None => m.top(),
            })
            .unwrap_or(self.active);
        let ws = opened.workspace.map_or(ws, |w| w.0);
        debug!(?info, ws = ws + 1, floating, ?cover, ?place, "новое окно");
        // Анимации окна — свои, если так велят правила.
        self.animator.set_window(id, decision.animations);
        let kind = Kind {
            floating,
            cover,
            place,
        };
        self.with_workspace(ws, |w, env| w.add(&info, env, kind));
        if ws == self.active {
            self.focus_window(Some(id));
        } else {
            // Стол не в фокусе: окно ждёт там, фокус не трогаем.
            self.relayout();
        }
    }

    /// Закрыть стол окном (весь экран, развернуть) или открыть обратно.
    /// Окно ещё не на столе — запомним до его появления.
    pub fn set_cover(&mut self, id: WindowId, cover: Option<Cover>) {
        let Some(ws) = self.workspace_of(id) else {
            match cover {
                Some(cover) => self.wanted_cover.insert(id, cover),
                None => self.wanted_cover.remove(&id),
            };
            return;
        };
        self.workspaces[ws].set_cover(id, cover);
        if cover.is_some() && ws == self.active {
            self.focus_window(Some(id));
        } else {
            self.relayout();
        }
    }

    /// Программа просит весь экран или развернуть окно (`on`) или вернуть
    /// как было. Вернуть просят только то, что есть: «не во весь экран» не
    /// сворачивает развёрнутое.
    pub fn request_cover(&mut self, id: WindowId, kind: Cover, on: bool) {
        let now = match self.workspace_of(id) {
            Some(ws) => self.workspaces[ws].kind(id).cover,
            None => self.wanted_cover.get(&id).copied(),
        };
        if on {
            self.set_cover(id, Some(kind));
        } else if now == Some(kind) {
            self.set_cover(id, None);
        }
    }

    /// Окно в фокусе — во весь экран или развернуть; уже так — вернуть.
    fn toggle_cover(&mut self, kind: Cover) {
        let ws = self.active;
        let Some(id) = self.workspaces[ws].focused else {
            return;
        };
        let now = self.workspaces[ws].kind(id).cover;
        self.set_cover(id, (now != Some(kind)).then_some(kind));
    }

    /// Развернуть окно в фокусе или вернуть. Окно макета сначала
    /// разворачивает макет по-своему (scrolling — колонку на всю ширину);
    /// не умеет — ядро закрывает стол окном, как и плавающим.
    fn maximize(&mut self) {
        let ws = self.active;
        let Some(id) = self.workspaces[ws].focused else {
            return;
        };
        let kind = self.workspaces[ws].kind(id);
        if kind.cover.is_none() && !kind.floating {
            let response = self.with_workspace(ws, |w, env| w.command(&Command::Maximize, env));
            if response != Response::Ignored {
                self.focus_window(Some(id));
                return;
            }
        }
        self.toggle_cover(Cover::Maximized);
    }

    /// Окно в фокусе — плавать или обратно в макет.
    fn toggle_floating(&mut self) {
        let ws = self.active;
        let Some(id) = self.workspaces[ws].focused else {
            return;
        };
        let info = self.info(id);
        self.with_workspace(ws, |w, env| w.toggle_floating(&info, env));
        let floating = self.workspaces[ws].is_floating(id);
        self.ext_window_floating(id, floating);
        self.focus_window(Some(id));
    }

    /// Слои над окнами монитора. Полноэкранное окно закрывает панели (Top);
    /// лаунчер, забравший клавиатуру, всё равно виден — на своём мониторе.
    pub fn layers_above(&self, output: &Output) -> &'static [Layer] {
        let exclusive_here = self.exclusive_layer.as_ref().is_some_and(|s| {
            layer_map_for_output(output)
                .layer_for_surface(s, WindowSurfaceType::TOPLEVEL)
                .is_some()
        });
        if self.fullscreen_on(output) && !exclusive_here {
            &[Layer::Overlay]
        } else {
            &[Layer::Overlay, Layer::Top]
        }
    }

    /// Слои под окнами. Под полноэкранным — только обои: сквозь прозрачное
    /// окно видно их, а не панель (waybar по умолчанию живёт в Bottom).
    pub fn layers_below(&self, output: &Output) -> &'static [Layer] {
        if self.fullscreen_on(output) {
            &[Layer::Background]
        } else {
            &[Layer::Bottom, Layer::Background]
        }
    }

    fn output_at(&self, pos: LogicalPoint<f64, Logical>) -> Option<&Output> {
        let monitor = self.monitors.get(self.monitors.at(pos.x, pos.y)?)?;
        self.space.outputs().find(|o| o.name() == monitor.name)
    }

    /// Слои над окнами монитора под точкой.
    pub fn layers_above_at(&self, pos: LogicalPoint<f64, Logical>) -> &'static [Layer] {
        self.output_at(pos)
            .map_or(&[Layer::Overlay, Layer::Top], |o| self.layers_above(o))
    }

    /// Слои под окнами монитора под точкой.
    pub fn layers_below_at(&self, pos: LogicalPoint<f64, Logical>) -> &'static [Layer] {
        self.output_at(pos)
            .map_or(&[Layer::Bottom, Layer::Background], |o| {
                self.layers_below(o)
            })
    }

    /// Полноэкранное окно на мониторе.
    pub fn fullscreen_on(&self, output: &Output) -> bool {
        self.output_workspace(output).is_some_and(|(ws, _)| {
            self.workspaces[ws]
                .cover
                .is_some_and(|(_, c)| c == Cover::Fullscreen)
        })
    }

    /// Окно закрылось.
    pub fn window_destroyed(&mut self, id: WindowId) {
        // Картинку — пока окно ещё есть: она растает на его месте.
        if self.animator.wants_close(id)
            && let Some(ws) = self.workspace_of(id)
        {
            let snapshot = self
                .animator
                .snapshots
                .remove(&id)
                .or_else(|| self.snapshot(id));
            let snapshot = snapshot.and_then(|s| self.effect_window_closed(id, s, ws));
            if let Some(snapshot) = snapshot {
                let now = self.now();
                self.animator.closed(id, snapshot, ws, now);
            }
        }
        self.animator.forget(id);
        self.marks.remove(&id);
        self.focus_history.retain(|w| *w != id);
        let window = self.windows.remove(&id);
        self.geometries.remove(&id);
        if let Some(window) = &window {
            self.space.unmap_elem(window);
            self.queue_redraw();
        }
        let Some(ws) = self.workspace_of(id) else {
            return;
        };
        self.wanted_cover.remove(&id);
        self.with_workspace(ws, |ws, env| ws.remove(id, env));
        if ws == self.active {
            self.focus_window(self.workspaces[ws].focused);
        } else {
            self.relayout();
        }
        self.ext_window_left(id, ws, true);
    }

    // ── Конфиг на ходу ──────────────────────────────────────────────────

    /// Следить за слоями конфига: файлы, Соль, смена системы.
    pub fn watch_config(&mut self) {
        for watch in self.config_source.watch() {
            let source = Generic::new(watch, Interest::READ, Mode::Level);
            let added = self.loop_handle.insert_source(source, |_, watch, state| {
                if watch.as_ref().changed().unwrap_or(true) {
                    state.reload_config();
                }
                Ok(PostAction::Continue)
            });
            if let Err(e) = added {
                warn!("конфиг: слежка не включилась: {e}");
            }
        }
    }

    /// Слой конфига поменялся. На ходу применяются анимации, правила (для
    /// новых окон), сочетания и `[input]`; остальное —
    /// после перезапуска, о чём скажет журнал. Конфиг с ошибкой не
    /// применяется вовсе: работает прежний.
    pub fn reload_config(&mut self) {
        let (config, table) = match self.config_source.load() {
            Ok(loaded) => loaded,
            Err(e) => {
                warn!("конфиг не применён: {e:#}");
                return;
            }
        };
        if table == self.config_table {
            return;
        }
        let old = std::mem::replace(&mut self.config_table, table);
        let new = &self.config_table;
        let changed = |key: &str| old.get(key) != new.get(key);
        let plugins_changed = changed("plugins");
        let outputs_changed = changed("outputs");
        let mut relayout = false;
        let input =
            |table: &toml::Table, key: &str| table.get("input").and_then(|i| i.get(key)).cloned();
        let input_changed = |key: &str| input(&old, key) != input(new, key);
        let mut later: Vec<String> = old
            .keys()
            .chain(new.keys())
            .filter(|key| changed(key) && !LIVE.contains(&key.as_str()))
            .map(|key| key.to_string())
            .collect();
        later.sort();
        later.dedup();
        let pointers_changed = ["mouse", "touchpad"].into_iter().any(input_changed);
        let keyboard_changed = [
            "xkb-layout",
            "xkb-variant",
            "xkb-options",
            "repeat-delay",
            "repeat-rate",
        ]
        .into_iter()
        .any(input_changed);

        // Плагины — прежде сочетаний: сочетания сверяются с новым списком.
        if plugins_changed {
            match self.apply_plugins(&config) {
                Ok(()) => later.retain(|key| key != "plugins"),
                Err(e) => warn!("плагины не применены: {e:#}"),
            }
        }
        self.animator.config = config.animations;
        Rules::check_keys(&config.rules, &plugins::rule_keys());
        match Rules::compile(&config.rules) {
            Ok(rules) => self.rules = rules,
            Err(e) => warn!("правила не применены: {e:#}"),
        }
        let modkey = binds::modifier(config.input.modifier, self.nested);
        match binds::parse(&config.binds, &config.modes, modkey, &self.registry) {
            Ok(binds) => {
                (self.binds, self.modkey) = (binds, modkey);
                // Режима, в котором были, больше нет — обычные сочетания.
                if let Some(mode) = &self.mode
                    && !self.binds.modes.contains_key(mode)
                {
                    self.set_mode(None);
                }
            }
            Err(e) => warn!("сочетания не применены: {e:#}"),
        }
        self.focus_follows_mouse = config.input.focus_follows_mouse;
        self.cursor_config(&config.input);
        self.workspace_config = config.workspaces;
        // Глобал явной синхронизации создаётся при запуске.
        if config.render.explicit_sync != self.render.explicit_sync {
            later.push("render.explicit-sync".into());
        }
        self.render.direct_scanout = config.render.direct_scanout;
        self.render.hidden_frames = config.render.hidden_frames;
        // Таблицы макетов: и столам, где макет уже стоит, и будущим.
        for name in self.registry.layouts() {
            if !later.iter().any(|key| key == name) {
                continue;
            }
            // Плагин бывает и макетом, и дополнением: тогда ключ уберёт он.
            if !self.extensions.iter().any(|l| l.plugin == name) {
                later.retain(|key| key != name);
            }
            let table = match self.config_table.get(name) {
                Some(toml::Value::Table(table)) => table.clone(),
                _ => toml::Table::new(),
            };
            match self.registry.set_layout_table(name, table) {
                Ok(settings) => {
                    for ws in &mut self.workspaces {
                        if let Err(e) = ws.configure_layout(name, settings) {
                            warn!("[{name}] не применено: {e}");
                        }
                    }
                    relayout = true;
                }
                Err(e) => warn!("[{name}] не применено: {e:#}"),
            }
        }
        if relayout {
            self.relayout();
        }
        // Таблицы дополнений — на ходу: их принимает само дополнение.
        let extended: Vec<&'static str> = self.extensions.iter().map(|l| l.plugin).collect();
        for plugin in extended {
            if !later.iter().any(|key| key == plugin) {
                continue;
            }
            let table = match self.config_table.get(plugin) {
                Some(toml::Value::Table(table)) => table.clone(),
                _ => toml::Table::new(),
            };
            if self.ext_configure(plugin, table) {
                later.retain(|key| key != plugin);
            }
        }
        if let Ok(mut permissions) = self.permissions.write() {
            *permissions = config.permissions;
        }
        if outputs_changed {
            self.configure_outputs(config.outputs);
        }
        if pointers_changed {
            self.mouse = config.input.mouse.clone();
            self.touchpad = config.input.touchpad.clone();
            self.configure_devices();
        }
        if keyboard_changed {
            let input = &config.input;
            let xkb = xkb_config(input);
            let keyboard = self
                .seat
                .get_keyboard()
                .expect("клавиатура добавлена при запуске");
            if let Err(e) = keyboard.set_xkb_config(self, xkb) {
                warn!("раскладка из [input] не применена: {e:?}");
            }
            keyboard.change_repeat_info(input.repeat_rate, input.repeat_delay);
            self.held.repeat_info = (input.repeat_delay, input.repeat_rate);
        }
        if later.is_empty() {
            info!("конфиг применён");
        } else {
            info!("конфиг применён; после перезапуска: {}", later.join(", "));
        }
        self.queue_redraw();
    }

    // ── Мониторы ────────────────────────────────────────────────────────

    /// Бэкенд включил монитор: у него свои столы, открыт первый.
    pub fn monitor_added(&mut self, output: &Output) {
        let Some(area) = self.output_area(output) else {
            return;
        };
        let name = output.name();
        let Some(workspaces) = self.workspace_set(&name) else {
            return;
        };
        self.monitors.add(&name, area, workspaces);
        // Вернулся, пока окна его ждали: всё на местах.
        if let Some((gone, _)) = self.departed.remove(&name) {
            self.monitors.reopen(&name, gone.current);
            info!(
                "{name} вернулся: столы как были, открыт {}",
                gone.current + 1
            );
        } else {
            info!("{name}: столы 1–{WORKSPACES}, открыт 1");
        }
        // Первый монитор — сразу в фокусе.
        if self.monitors.iter().count() == 1 {
            self.focus_monitor(0, false);
        } else {
            self.relayout();
        }
    }

    /// Столы монитора `name`: его прежние, если он уже был, иначе новые.
    /// Первому монитору достаются столы, созданные при запуске.
    fn workspace_set(&mut self, name: &str) -> Option<Vec<usize>> {
        if let Some(set) = self.homes.get(name) {
            return Some(set.clone());
        }
        let first = self.homes.is_empty();
        let set: Vec<usize> = if first {
            (0..self.workspaces.len()).collect()
        } else {
            let start = self.workspaces.len();
            for name in self.workspace_layouts.clone() {
                match self.registry.new_layout(&name) {
                    Ok(layout) => self.workspaces.push(Workspace::new(&name, layout)),
                    Err(e) => {
                        warn!("макет «{name}» для нового монитора: {e:#}");
                        self.workspaces.truncate(start);
                        return None;
                    }
                }
            }
            (start..self.workspaces.len()).collect()
        };
        self.homes.insert(name.to_owned(), set.clone());
        Some(set)
    }

    /// Монитор отключили. Его окна ждут его на своих столах
    /// `DEPARTURE_GRACE`: вернётся — всё на местах. Не вернулся — окна
    /// переезжают на столы с теми же номерами монитора в фокусе.
    pub fn monitor_removed(&mut self, output: &Output) {
        self.close_layers(output);
        self.forget_lock_surface(&output.name());
        self.screencopy_output_gone(output);
        let name = output.name();
        let Some(gone) = self.monitors.remove(&name) else {
            return;
        };
        self.hide_workspace(gone.workspace());
        if let Some(overlay) = gone.overlay {
            self.hide_workspace(overlay.workspace.0);
        }
        self.dims.remove(&name);
        self.departures += 1;
        let departure = self.departures;
        self.departed.insert(name.clone(), (gone, departure));
        let timer = Timer::from_duration(DEPARTURE_GRACE);
        let added = self.loop_handle.insert_source(timer, move |_, _, state| {
            state.departure_over(&name, departure);
            TimeoutAction::Drop
        });
        if let Err(e) = added {
            warn!("таймер отключённого монитора: {e}");
        }
        if let Some(index) = self.monitors.focused_index() {
            self.focus_monitor(index, true);
        }
    }

    /// Отключённый монитор так и не вернулся: его окна — соседу.
    fn departure_over(&mut self, name: &str, departure: u64) {
        if self.departed.get(name).is_none_or(|(_, d)| *d != departure) {
            return;
        }
        // Мониторов нет совсем — окнам ждать больше негде, пусть ждут.
        let Some(target) = self.monitors.focused().map(|m| m.workspaces.clone()) else {
            return;
        };
        let Some((gone, _)) = self.departed.remove(name) else {
            return;
        };
        let here = self
            .monitors
            .focused()
            .map_or_else(String::new, |m| m.name.clone());
        info!("{name} не вернулся: его окна — на {here}");
        for (from, to) in gone.workspaces.iter().zip(target) {
            for id in self.workspaces[*from].windows.clone() {
                let info = self.info(id);
                let kind = self.with_workspace(*from, |ws, env| ws.remove(id, env));
                self.with_workspace(to, |ws, env| ws.add(&info, env, kind));
                self.animator.stop_move(id);
            }
        }
        if let Some(index) = self.monitors.focused_index() {
            self.focus_monitor(index, false);
        }
    }

    /// У монитора сменился режим, масштаб или место.
    pub fn monitor_changed(&mut self, output: &Output) {
        if let Some(area) = self.output_area(output) {
            self.monitors.set_area(&output.name(), area);
        }
        layer_map_for_output(output).arrange();
        self.resize_lock_surface(output);
        self.update_work_area(output);
        self.relayout();
    }

    fn output_area(&self, output: &Output) -> Option<Rect> {
        let g = self.space.output_geometry(output)?;
        Some(Rect::new(g.loc.x, g.loc.y, g.size.w, g.size.h))
    }

    /// Где раскладывается стол: на мониторе, чей он, без краёв под панели.
    /// Где раскладывается стол `ws`, в общих координатах: свободная часть
    /// его монитора, у стола поверх — с его отступом. Стол ничей (спецстол
    /// спрятан) — как на мониторе в фокусе.
    pub fn workspace_area(&self, ws: usize) -> Option<Rect> {
        let monitor = self
            .monitors
            .owner(ws)
            .and_then(|i| self.monitors.get(i))
            .or(self.monitors.focused())?;
        Some(match monitor.overlay {
            Some(o) if o.workspace.0 == ws => inset(monitor.work, o.margin),
            _ => monitor.work,
        })
    }

    /// Стол, который показывает монитор, и место монитора.
    pub fn output_workspace(&self, output: &Output) -> Option<(usize, Rect)> {
        self.monitors
            .by_name(&output.name())
            .map(|m| (m.workspace(), m.area))
    }

    /// Окна стола на экране, снизу вверх. Окно рисуется и ловит мышь только на
    /// мониторе своего стола, даже если заехало за его край.
    pub fn shown_windows(&self, ws: usize) -> impl DoubleEndedIterator<Item = &Window> {
        let members = &self.workspaces[ws].windows;
        self.space
            .elements()
            .filter(move |w| Self::window_id(w).is_some_and(|id| members.contains(&id)))
    }

    /// Плавающие и вынутые из макета окна соседних мониторов, заехавшие на
    /// монитор `index`, снизу вверх. Их видно и здесь, поверх окон этого
    /// монитора; окна макета за край своего монитора не выходят.
    pub fn spilled(&self, index: usize) -> Vec<&Window> {
        let Some(here) = self.monitors.get(index).map(|m| m.area) else {
            return Vec::new();
        };
        let here = Rectangle::new((here.x, here.y).into(), (here.w, here.h).into());
        let mut out = Vec::new();
        for (i, monitor) in self.monitors.iter().enumerate() {
            if i == index {
                continue;
            }
            let ws = monitor.workspace();
            let free = |id: WindowId| {
                let w = &self.workspaces[ws];
                w.is_floating(id) || w.is_lifted(id)
            };
            out.extend(self.shown_windows(ws).filter(|w| {
                Self::window_id(w).is_some_and(free)
                    && self.window_bbox(w).is_some_and(|b| b.overlaps(here))
            }));
        }
        out
    }

    /// Окно без теней, в общих координатах. Space хранит угол поверхности
    /// вместе с тенью (так окна ставит `arrange`), а `element_geometry` и
    /// `element_bbox` из Smithay считают его углом самого окна и ошибаются
    /// на ширину тени — поэтому свои.
    pub fn window_geometry(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let loc = self.space.element_location(window)?;
        let g = window.geometry();
        Some(Rectangle::new(loc + g.loc, g.size))
    }

    /// Всё, что окно рисует: с тенями и меню, в общих координатах.
    pub fn window_bbox(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let loc = self.space.element_location(window)?;
        let b = window.bbox();
        Some(Rectangle::new(loc + b.loc, b.size))
    }

    /// Окна, видные на мониторе `index`, сверху вниз: заехавшие с соседних,
    /// потом свои.
    fn stacked(&self, index: usize) -> Vec<&Window> {
        let Some(monitor) = self.monitors.get(index) else {
            return Vec::new();
        };
        // Под столом поверх стол затемнён и мышь не ловит.
        if let Some(over) = monitor.over() {
            return self.shown_windows(over).rev().collect();
        }
        let ws = monitor.workspace();
        let mut out: Vec<&Window> = self.spilled(index).into_iter().rev().collect();
        out.extend(self.shown_windows(ws).rev());
        out
    }

    pub fn hide_workspace(&mut self, ws: usize) {
        for id in &self.workspaces[ws].windows {
            if let Some(window) = self.windows.get(id) {
                self.space.unmap_elem(window);
            }
        }
    }

    /// Фокус монитору `index` и его открытому столу. `warp` — курсор туда
    /// же: фокус сменили с клавиатуры, и курсор не должен тут же вернуть его
    /// обратно.
    fn focus_monitor(&mut self, index: usize, warp: bool) {
        self.monitors.focus(index);
        if let Some(monitor) = self.monitors.focused() {
            self.active = monitor.top();
        }
        self.focus_window(self.workspaces[self.active].focused);
        if warp {
            self.warp_to_focus();
        }
    }

    /// Курсор — на окно в фокусе или в середину монитора в фокусе, если он
    /// сейчас на другом мониторе.
    fn warp_to_focus(&mut self) {
        let Some(monitor) = self.monitors.focused_index() else {
            return;
        };
        let pointer = self.seat.get_pointer().unwrap();
        let here = pointer.current_location();
        if self.monitors.at(here.x, here.y) == Some(monitor) {
            return;
        }
        let area = self.monitors.get(monitor).unwrap().area;
        let center = |g: Rectangle<i32, Logical>| {
            let g = g.to_f64();
            LogicalPoint::from((g.loc.x + g.size.w / 2.0, g.loc.y + g.size.h / 2.0))
        };
        let window = self.workspaces[self.active]
            .focused
            .and_then(|id| self.windows.get(&id))
            .and_then(|w| self.window_geometry(w))
            .map(center)
            .filter(|c| self.monitors.at(c.x, c.y) == Some(monitor));
        let to = match window {
            Some(c) => c,
            None => (
                area.x as f64 + area.w as f64 / 2.0,
                area.y as f64 + area.h as f64 / 2.0,
            )
                .into(),
        };
        let time = self.now().as_millis() as u32;
        self.pointer_to(to, time);
    }

    /// Курсор сдвинулся: монитор под ним — в фокус, и окно под ним тоже,
    /// если так в конфиге. Окно, видное не целиком, фокус не забирает: макет
    /// сдвинул бы ленту к нему, и под курсором оказалось бы другое окно.
    pub fn hover(&mut self, pos: LogicalPoint<f64, Logical>) {
        if self.is_locked()
            || self.input_grab().is_some()
            || self.seat.get_pointer().unwrap().is_grabbed()
        {
            return;
        }
        let Some(index) = self.monitors.at(pos.x, pos.y) else {
            return;
        };
        if Some(index) != self.monitors.focused_index() {
            self.focus_monitor(index, false);
        }
        if !self.focus_follows_mouse {
            return;
        }
        let Some(window) = self.window_under(pos) else {
            return;
        };
        let (Some(id), Some(geometry)) = (Self::window_id(&window), self.window_geometry(&window))
        else {
            return;
        };
        let area = self.monitors.get(index).unwrap().area;
        let monitor = Rectangle::new((area.x, area.y).into(), (area.w, area.h).into());
        let here = self.workspaces[self.active].windows.contains(&id);
        if here
            && Some(id) != self.workspaces[self.active].focused
            && monitor.contains_rect(geometry)
        {
            // Без макета: плавающее окно от наведения не всплывает.
            self.workspaces[self.active].hover(id);
            self.keyboard_focus(Some(id));
        }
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
    pub fn with_workspace<R>(
        &mut self,
        index: usize,
        f: impl FnOnce(&mut Workspace, &Env) -> R,
    ) -> R {
        let monitor = self
            .monitors
            .owner(index)
            .and_then(|i| self.monitors.get(i))
            .or(self.monitors.focused());
        let (area, full) = match (monitor, self.workspace_area(index)) {
            (Some(m), Some(r)) => (
                Rect::new(0, 0, r.w, r.h),
                // Весь монитор — от угла места стола.
                Rect::new(m.area.x - r.x, m.area.y - r.y, m.area.w, m.area.h),
            ),
            _ => (Rect::default(), Rect::default()),
        };
        let geometries = &self.geometries;
        let sizes = |id: WindowId| {
            geometries
                .get(&id)
                .map_or(Size::default(), |g| Size::new(g.size.w, g.size.h))
        };
        let env = Env {
            area,
            full,
            sizes: &sizes,
            insets: self.insets,
        };
        f(&mut self.workspaces[index], &env)
    }

    /// Разложить столы на всех мониторах.
    pub fn relayout(&mut self) {
        let shown: Vec<(usize, Rect)> = self
            .monitors
            .iter()
            .flat_map(|m| std::iter::once(m.workspace()).chain(m.over()))
            .filter_map(|ws| Some((ws, self.workspace_area(ws)?)))
            .collect();
        for (ws, area) in shown {
            self.arrange(ws, area);
        }
        self.prune_tabs();
        // Затемнение — во весь монитор, где показан стол поверх.
        let dimmed: Vec<(String, Rect, f32)> = self
            .monitors
            .iter()
            .filter_map(|m| Some((m.name.clone(), m.area, m.overlay?.dim)))
            .collect();
        for (name, area, dim) in dimmed {
            self.dims
                .entry(name)
                .or_default()
                .update((area.w, area.h), [0.0, 0.0, 0.0, dim]);
        }
        self.queue_redraw();
    }

    /// Спросить макет стола, где стоят окна, и поставить их на монитор `area`.
    fn arrange(&mut self, ws: usize, area: Rect) {
        let placements = self.with_workspace(ws, |w, env| w.arrange(env));
        let focused = self.workspaces[ws].focused;
        trace!(ws = ws + 1, layout = %self.workspaces[ws].layout, ?focused, ?placements, "раскладка");

        let bars = self.workspaces[ws].tab_bars();
        self.set_tabs(ws, area, bars, &placements);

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
            let cover = self.workspaces[ws].kind(placement.id).cover;
            let request = self.workspaces[ws].request(placement.id);
            configure(window, &placement, request, activated, cover);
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
            // Было видно в обзоре, а стол только что открыли — тоже едет.
            let shown = self.space.element_location(window).is_some() || self.in_view(placement.id);
            let now = self.now();
            let size = placement.size.map(|s| (f64::from(s.w), f64::from(s.h)));
            self.animator.place(placement.id, target, size, shown, now);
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
        self.keyboard_focus(id);
    }

    /// Клавиатура — окну `id`; активным рисуется оно же. Пока клавиатуру
    /// держит лаунчер, окно лишь запоминается.
    fn keyboard_focus(&mut self, id: Option<WindowId>) {
        if let Some(id) = id
            && self.focus_history.first() != Some(&id)
        {
            self.focus_history.retain(|w| *w != id);
            self.focus_history.insert(0, id);
        }
        // Ввод взяло дополнение (обзор): окну он вернётся, когда отпустят.
        if self.input_grab().is_some() {
            self.relayout();
            return;
        }
        if self.exclusive_layer.is_none() && !self.is_locked() {
            let surface = id
                .and_then(|id| self.windows.get(&id))
                .and_then(|w| w.toplevel())
                .map(|t| t.wl_surface().clone());
            self.set_keyboard(surface);
        }
        self.relayout();
    }

    /// Клавиатура — поверхности `surface` (окну, панели, лаунчеру). Меню с
    /// захватом от другой поверхности при этом закрываются: фокус увёл сам
    /// композитор (другой стол, лаунчер, блокировка), а не щелчок.
    pub fn set_keyboard(&mut self, surface: Option<WlSurface>) {
        if (self.popup_grab.as_ref()).is_some_and(|g| Some(&g.root) != surface.as_ref()) {
            self.drop_popup_grab(true);
        }
        let keyboard = self
            .seat
            .get_keyboard()
            .expect("клавиатура добавлена при запуске");
        keyboard.set_focus(self, surface, SERIAL_COUNTER.next_serial());
    }

    /// Левый верхний угол окна на его мониторе, как его видит макет.
    pub fn window_loc(&self, window: &Window) -> Option<Point> {
        let id = Self::window_id(window)?;
        let area = self.workspace_area(self.workspace_of(id)?)?;
        let loc = self.space.element_location(window)? + window.geometry().loc;
        Some(Point::new(loc.x - area.x, loc.y - area.y))
    }

    /// Окно на его мониторе: угол, как его видит макет, и размер.
    pub fn window_rect(&self, id: WindowId) -> Option<Rect> {
        let window = self.windows.get(&id)?;
        let loc = self.window_loc(window)?;
        let size = window.geometry().size;
        Some(Rect::new(loc.x, loc.y, size.w, size.h))
    }

    /// Плавающее окно тянут за края. `from` — где оно было, когда его взяли.
    pub fn resize_window(&mut self, id: WindowId, edges: Edges, from: Rect, delta: Point) {
        let Some(ws) = self.workspace_of(id) else {
            return;
        };
        let limits = self.windows.get(&id).map(size_limits).unwrap_or_default();
        if self.with_workspace(ws, |w, env| w.resize(id, edges, from, delta, limits, env)) {
            self.relayout();
            // Край — под курсором, без догоняния; у окна макета вслед за
            // границей двигаются и соседи.
            let moved: Vec<WindowId> = if self.workspaces[ws].is_floating(id) {
                vec![id]
            } else {
                self.workspaces[ws].windows.clone()
            };
            for id in moved {
                self.animator.stop_move(id);
            }
        }
    }

    pub fn resize_done(&mut self, id: WindowId) {
        if let Some(ws) = self.workspace_of(id) {
            self.with_workspace(ws, |w, env| w.resize_done(id, env));
            self.relayout();
        }
    }

    /// Окно отпустили: стрелка обычная, место — дополнениям.
    pub fn grab_done(&mut self, id: WindowId) {
        self.dragged = None;
        self.cursor_status = CursorImageStatus::default_named();
        self.ext_window_placed(id);
    }

    /// Окно тащат мышью: его угол — в точку `to` общих координат. `false` —
    /// макет так не умеет.
    pub fn drag_window(&mut self, id: WindowId, to: Point) -> bool {
        let Some(ws) = self.workspace_of(id) else {
            return false;
        };
        let Some(area) = self.workspace_area(ws) else {
            return false;
        };
        let to = Point::new(to.x - area.x, to.y - area.y);
        let moved = self.with_workspace(ws, |w, env| w.drag(id, to, env));
        if moved {
            self.relayout();
            // Окно — под курсором, без догоняния.
            self.animator.stop_move(id);
        }
        moved
    }

    /// Окно с соседнего монитора: фокус — его монитору, иначе фокус окна
    /// попал бы на чужой стол.
    pub fn focus_owner(&mut self, id: WindowId) {
        if let Some(index) = self
            .workspace_of(id)
            .and_then(|ws| self.monitors.of_workspace(ws))
            && Some(index) != self.monitors.focused_index()
        {
            self.focus_monitor(index, false);
        }
    }

    /// Вынуть окно из макета, чтобы тащить мышью (макет сам так не умеет).
    /// Окно спрятанного стола (его тащат в обзоре) — с того места, где его
    /// ставит макет.
    pub fn lift_window(&mut self, id: WindowId) -> bool {
        let Some(ws) = self.workspace_of(id) else {
            return false;
        };
        let rect = self.window_rect(id).or_else(|| {
            self.window_rects_of(ws)
                .into_iter()
                .find(|(w, _)| *w == id)
                .map(|(_, r)| r)
        });
        let Some(rect) = rect else {
            return false;
        };
        let lifted = self.with_workspace(ws, |w, env| w.lift(id, rect, env));
        if lifted {
            self.relayout();
            self.animator.stop_move(id);
        }
        lifted
    }

    /// У края окна под точкой: какого окна и какие края. Решает геометрия
    /// окна, а не его поверхность: невидимая рамка GTK заходит в зазор между
    /// окнами, и клик туда забрало бы окно. Над самим окном и над его
    /// всплывающим меню — нет.
    pub fn edge_under(&self, pos: LogicalPoint<f64, Logical>) -> Option<(WindowId, Edges)> {
        if self.is_locked() {
            return None;
        }
        // Полоска вкладок над окном — не его край.
        if self.tab_at(pos).is_some() {
            return None;
        }
        if self
            .layer_surface_under(pos, self.layers_above_at(pos))
            .is_some()
        {
            return None;
        }
        let index = self.monitors.at(pos.x, pos.y)?;
        let stacked = self.stacked(index);
        let popup = stacked.iter().any(|w| {
            self.space.element_location(w).is_some_and(|loc| {
                w.surface_under(pos - loc.to_f64(), WindowSurfaceType::POPUP)
                    .is_some()
            })
        });
        if popup {
            return None;
        }
        let at = Point::new(pos.x.floor() as i32, pos.y.floor() as i32);
        // В зазоре между окнами макета полосы двух окон перекрываются.
        let mut found: Vec<(WindowId, Edges, bool)> = Vec::new();
        for w in stacked {
            let (Some(id), Some(g)) = (Self::window_id(w), self.window_geometry(w)) else {
                continue;
            };
            let rect = Rect::new(g.loc.x, g.loc.y, g.size.w, g.size.h);
            let inside = at.x >= rect.x
                && at.x < rect.x + rect.w
                && at.y >= rect.y
                && at.y < rect.y + rect.h;
            // Над окном: края окон под ним не в счёт.
            if inside {
                if found.is_empty() {
                    return None;
                }
                break;
            }
            let Some(ws) = self.workspace_of(id) else {
                continue;
            };
            let workspace = &self.workspaces[ws];
            if workspace.is_lifted(id) || workspace.kind(id).cover.is_some() {
                continue;
            }
            let edges = Edges::near(rect, at, EDGE_BAND);
            if !edges.is_empty() {
                found.push((id, edges, workspace.is_floating(id)));
            }
        }
        // Плавающее сверху — его. Иначе — окно слева или сверху от зазора:
        // его правый или нижний край идёт за курсором в любом макете, а
        // левый край колонки scrolling стоит на месте.
        match found.first() {
            Some(&(id, edges, true)) => Some((id, edges)),
            _ => found
                .iter()
                .find(|(_, e, _)| e.right || e.bottom)
                .or(found.first())
                .map(|&(id, edges, _)| (id, edges)),
        }
    }

    /// Окно отпустили, курсор в `pointer`. Он на другом мониторе — окно
    /// переезжает на его стол и встаёт там, где его бросили. Окно, вынутое
    /// из макета, макет (того стола, куда бросили) ставит по точке. Зовётся
    /// из захвата мыши: саму мышь здесь не трогать, её замок занят.
    pub fn drop_window(&mut self, id: WindowId, pointer: LogicalPoint<f64, Logical>) {
        self.clear_drop_hint();
        let Some(target) = self.monitors.at(pointer.x, pointer.y) else {
            return;
        };
        let (Some(from), Some(monitor)) = (self.workspace_of(id), self.monitors.get(target)) else {
            return;
        };
        let to = monitor.top();
        let Some(area) = self.workspace_area(to) else {
            return;
        };
        if self.workspaces[from].is_lifted(id) {
            let info = self.info(id);
            let at = Point::new(pointer.x as i32 - area.x, pointer.y as i32 - area.y);
            if to != from {
                self.with_workspace(from, |ws, env| ws.remove(id, env));
            }
            self.with_workspace(to, |ws, env| ws.land(&info, at, env));
            if to != from {
                self.focus_monitor(target, false);
            }
            self.focus_window(Some(id));
            return;
        }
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
        let kind = self.with_workspace(from, |ws, env| ws.remove(id, env));
        self.with_workspace(to, |ws, env| {
            ws.add(&info, env, kind);
            ws.drag(id, Point::new(at.x - area.x, at.y - area.y), env);
        });
        self.focus_monitor(target, false);
    }

    /// Окно бросили на стол `to` в точку `at` (координаты места стола) из
    /// вида дополнения, как Mod+мышью: окно макета макет ставит по точке,
    /// плавающее встаёт углом в `corner`. Закрывшее стол — просто переезжает.
    pub fn drop_window_at(&mut self, id: WindowId, to: usize, at: Point, corner: Point) {
        let Some(from) = self.workspace_of(id) else {
            return;
        };
        if to >= self.workspaces.len() {
            return;
        }
        let info = self.info(id);
        if self.workspaces[from].is_floating(id) {
            if to != from {
                let kind = self.with_workspace(from, |ws, env| ws.remove(id, env));
                self.with_workspace(to, |ws, env| ws.add(&info, env, kind));
            }
            self.with_workspace(to, |ws, env| ws.drag(id, corner, env));
        } else if self.workspaces[from].is_lifted(id) || self.lift_window(id) {
            if to != from {
                self.with_workspace(from, |ws, env| ws.remove(id, env));
            }
            self.with_workspace(to, |ws, env| ws.land(&info, at, env));
        } else if to != from {
            let kind = self.with_workspace(from, |ws, env| ws.remove(id, env));
            self.with_workspace(to, |ws, env| ws.adopt(&info, env, kind));
        }
        if self.monitors.of_workspace(to).is_none()
            && let Some(window) = self.windows.get(&id)
        {
            self.space.unmap_elem(window);
        }
        // Окно — под курсором: с прежнего места ехать нечему.
        self.animator.settle(id);
        self.focus_window(self.workspaces[self.active].focused);
    }

    /// Вынутое окно — обратно на его стол.
    pub fn unlift_window(&mut self, id: WindowId) {
        let Some(ws) = self.workspace_of(id) else {
            return;
        };
        if self.workspaces[ws].is_lifted(id) {
            let info = self.info(id);
            self.with_workspace(ws, |w, env| w.put_back(&info, env));
            self.relayout();
        }
    }

    /// Окно под точкой — только на столе монитора, где точка, и если его не
    /// закрывает панель.
    pub fn window_under(&self, pos: LogicalPoint<f64, Logical>) -> Option<Window> {
        if self
            .layer_surface_under(pos, self.layers_above_at(pos))
            .is_some()
        {
            return None;
        }
        let index = self.monitors.at(pos.x, pos.y)?;
        let bar = self.tab_at(pos).is_some();
        self.stacked(index)
            .into_iter()
            .filter(|w| !bar || self.floats(w))
            .find(|w| {
                self.space.element_location(w).is_some_and(|loc| {
                    w.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL)
                        .is_some()
                })
            })
            .cloned()
    }

    /// Окно плавает поверх макета. Над полоской вкладок мышь получают
    /// только такие: невидимая рамка окна макета (GTK тянет за неё размер)
    /// полоску не закрывает.
    fn floats(&self, window: &Window) -> bool {
        Self::window_id(window).is_some_and(|id| {
            self.workspace_of(id)
                .is_some_and(|ws| self.workspaces[ws].is_floating(id))
        })
    }

    /// Поверхность под точкой: панели и оверлеи, окна, фон.
    pub fn surface_under(
        &self,
        pos: LogicalPoint<f64, Logical>,
    ) -> Option<(WlSurface, LogicalPoint<f64, Logical>)> {
        if self.is_locked() {
            return self.lock_surface_under(pos);
        }
        // Ввод у дополнения: окнам и панелям мышь не достаётся.
        if self.input_grab().is_some() {
            return None;
        }
        let above = |layers: &[Layer]| {
            self.layer_surface_under(pos, layers)
                .map(|(surface, at, _)| (surface, at))
        };
        if let Some(found) = above(self.layers_above_at(pos)) {
            return Some(found);
        }
        let index = self.monitors.at(pos.x, pos.y)?;
        let bar = self.tab_at(pos).is_some();
        self.stacked(index)
            .into_iter()
            .filter(|w| !bar || self.floats(w))
            .find_map(|w| {
                let loc = self.space.element_location(w)?;
                w.surface_under(pos - loc.to_f64(), WindowSurfaceType::ALL)
                    .map(|(s, p)| (s, (p + loc).to_f64()))
            })
            .or_else(|| above(self.layers_below_at(pos)))
    }

    /// Нажали на монитор: фокус ему, даже если окон под курсором нет.
    pub fn focus_monitor_at(&mut self, pos: LogicalPoint<f64, Logical>) {
        if let Some(index) = self.monitors.at(pos.x, pos.y)
            && Some(index) != self.monitors.focused_index()
        {
            self.focus_monitor(index, false);
        }
    }

    // ── Действия ────────────────────────────────────────────────────────

    pub fn run(&mut self, action: Action) {
        match action {
            Action::Spawn(command) => self.spawn_shell(&command),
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
            Action::Workspace(target) => self.go_to_workspace(target),
            Action::MoveToWorkspace(target, follow) => self.move_to_workspace(target, follow),
            Action::Plugin { plugin, name, args } => self.plugin_action(plugin, &name, &args),
            Action::KeyTaken {
                plugin,
                key,
                modifiers,
            } => self.ext_key_taken(plugin, &key, modifiers),
            Action::SetLayout(name) => self.set_layout(&name),
            Action::NextLayout => {
                let current = &self.workspaces[self.active].layout;
                let next = match self.cycle.iter().position(|n| n == current) {
                    Some(i) => self.cycle[(i + 1) % self.cycle.len()].clone(),
                    None => self.cycle[0].clone(),
                };
                self.set_layout(&next);
            }
            Action::KeyboardLayout(which) => self.switch_keyboard_layout(which),
            Action::Layout(command) => self.layout_command(command),
            Action::Fullscreen => self.toggle_cover(Cover::Fullscreen),
            Action::Maximize => self.maximize(),
            Action::Float => self.toggle_floating(),
            Action::FocusPanel => self.focus_next_panel(),
            Action::ScreenOff => self.screen_off_now(),
            Action::Mode(mode) => self.set_mode(mode),
            Action::Grabbed {
                key,
                pressed,
                modifiers,
            } => self.grabbed_key(&key, pressed, modifiers),
            Action::ShortcutsInhibit => self.toggle_shortcuts_inhibit(),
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
                    Some(monitor) => self.focus_monitor(monitor, true),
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
        // Плавающее окно сдвинули, поставили в середину, изменили размер.
        if let (Some(id), Response::Done, Command::Move(_) | Command::Custom { .. }) =
            (focused, response, &command)
        {
            self.ext_window_placed(id);
        }
    }

    /// Окно — на стол другого монитора, фокус — за ним.
    fn move_to_monitor(&mut self, id: WindowId, monitor: usize) {
        let (Some(from), Some(to)) = (
            self.workspace_of(id),
            self.monitors.get(monitor).map(|m| m.top()),
        ) else {
            return;
        };
        let info = self.info(id);
        let kind = self.with_workspace(from, |ws, env| ws.remove(id, env));
        self.with_workspace(to, |ws, env| ws.add(&info, env, kind));
        self.focus_monitor(monitor, true);
    }

    /// Запустить программу в этом композиторе.
    /// Окружение программ сеанса: и тех, что запускает Alchemist, и служб
    /// systemd с порталами (см. session.rs).
    pub fn session_env(&self) -> Vec<(&'static str, String)> {
        let mut env = vec![
            (
                "WAYLAND_DISPLAY",
                self.socket_name.to_string_lossy().into_owned(),
            ),
            // С консоли сеанс записан как tty; Electron и Chromium по этой
            // переменной решают, Wayland у них или X11.
            ("XDG_SESSION_TYPE", "wayland".into()),
            // По ней портал выбирает, кто снимает экран.
            ("XDG_CURRENT_DESKTOP", session::DESKTOP.into()),
        ];
        if let Some(display) = self.x_display() {
            env.push(("DISPLAY", display.into()));
        }
        if let Some(ipc) = &self.ipc {
            env.push((ipc::SOCKET_VAR, ipc.path().to_string_lossy().into_owned()));
        }
        env
    }

    /// Команда строкой, как в конфиге: через `sh -c` — с `~`, переменными и
    /// конвейерами.
    /// Включить раскладку клавиатуры: следующую, предыдущую или по номеру.
    pub fn switch_keyboard_layout(&mut self, which: crate::binds::KeyboardLayout) {
        use crate::binds::KeyboardLayout;
        use smithay::input::keyboard::Layout;
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        keyboard.with_xkb_state(self, |mut context| match which {
            KeyboardLayout::Next => context.cycle_next_layout(),
            KeyboardLayout::Prev => context.cycle_prev_layout(),
            KeyboardLayout::Number(n) => {
                let count = context.xkb().lock().unwrap().layouts().count() as u32;
                if n < count {
                    context.set_layout(Layout(n));
                }
            }
        });
    }

    /// Раскладки клавиатуры по порядку и какая включена: для панели.
    #[cfg(feature = "ipc")]
    pub fn keyboard_layouts(&mut self) -> (Vec<String>, usize) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return (Vec::new(), 0);
        };
        keyboard.with_xkb_state(self, |context| {
            let xkb = context.xkb().lock().unwrap();
            let names = xkb
                .layouts()
                .map(|l| xkb.layout_name(l).to_string())
                .collect();
            (names, xkb.active_layout().0 as usize)
        })
    }

    pub fn spawn_shell(&self, command: &str) {
        let mut process = Process::new("sh");
        process.arg("-c").arg(command);
        self.spawn(process);
    }

    pub fn spawn(&self, mut process: Process) {
        self.prepare(&mut process);
        match process.spawn() {
            // Ждём в отдельном потоке, иначе завершившийся процесс останется зомби.
            Ok(mut child) => {
                std::thread::spawn(move || child.wait());
            }
            Err(e) => warn!("не запустить {process:?}: {e}"),
        }
    }

    /// Окружение сеанса и чистые сигналы — всему, что запускаем.
    pub fn prepare(&self, process: &mut Process) {
        // X11 — через свой satellite. Нет его — и DISPLAY нет: X11-программы
        // не должны уйти во внешний сеанс. Так же и с сокетом: без своего
        // `alchemist msg` управлял бы внешним.
        process
            .env_remove("DISPLAY")
            .env_remove(ipc::SOCKET_VAR)
            .stdin(Stdio::null());
        process.envs(self.session_env());
        crate::signals::unblock_on_exec(process);
    }

    /// Показать окно и дать ему фокус: его монитор, его стол.
    pub fn activate_window(&mut self, id: WindowId) {
        let Some(ws) = self.workspace_of(id) else {
            return;
        };
        // Окно на ничьём спрятанном столе (спецстоле): показать его просят
        // у дополнений.
        if self.monitors.owner(ws).is_none() {
            self.ext_reveal(ws);
        }
        let Some(index) = self.monitors.owner(ws) else {
            return;
        };
        if self.monitors.focused_index() != Some(index) {
            self.focus_monitor(index, false);
        }
        if let Some(number) = self.monitors.get(index).and_then(|m| m.number_of(ws)) {
            self.switch_workspace(number);
        }
        self.focus_window(Some(id));
        // Курсор — на окно: иначе фокус под курсором вернул бы фокус
        // прежнему окну при первом же движении мыши.
        let here = self.seat.get_pointer().unwrap().current_location();
        let hovered = self.window_under(here).and_then(|w| Self::window_id(&w));
        if self.focus_follows_mouse && hovered != Some(id) {
            let center = self.windows.get(&id).and_then(|w| self.window_geometry(w));
            if let Some(g) = center {
                let to = (
                    g.loc.x as f64 + g.size.w as f64 / 2.0,
                    g.loc.y as f64 + g.size.h as f64 / 2.0,
                );
                let time = self.now().as_millis() as u32;
                self.pointer_to(to.into(), time);
            }
        } else {
            self.warp_to_focus();
        }
    }

    /// Открыть на мониторе в фокусе его стол номер `number` (с нуля).
    /// Стол `number` (с 1) на мониторе `name` — для панели на этом мониторе.
    pub fn show_workspace_on(&mut self, name: &str, number: usize) -> anyhow::Result<()> {
        let Some(index) = self.monitors.iter().position(|m| m.name == name) else {
            anyhow::bail!("монитора {name} нет");
        };
        if !(1..=WORKSPACES).contains(&number) {
            anyhow::bail!("столы — от 1 до {}", WORKSPACES);
        }
        if self.monitors.focused_index() != Some(index) {
            self.focus_monitor(index, false);
        }
        self.switch_workspace(number - 1);
        Ok(())
    }

    /// Номер стола `target` на мониторе в фокусе, с нуля.
    fn workspace_number(&self, target: Target) -> Option<usize> {
        let monitor = self.monitors.focused()?;
        let occupied = |ws: usize| !self.workspaces[ws].windows.is_empty();
        monitor.resolve(target, self.workspace_config.wrap, occupied)
    }

    fn go_to_workspace(&mut self, target: Target) {
        // Окно утащили на соседний монитор — столы листаются там.
        if self.dragged.is_some() {
            let at = self.seat.get_pointer().unwrap().current_location();
            self.focus_monitor_at(at);
        }
        let number = match (target, self.monitors.focused()) {
            // Mod+N на открытом столе N — назад, если так велит конфиг.
            (Target::Number(n), Some(m)) if n == m.current => self
                .workspace_config
                .back_and_forth
                .then(|| self.workspace_number(Target::Back))
                .flatten(),
            _ => self.workspace_number(target),
        };
        if let Some(number) = number {
            self.switch_workspace(number);
        }
    }

    fn switch_workspace(&mut self, number: usize) {
        // Где окно, которое тащат, — пока его стол не спрятали.
        let dragged = self.dragged.and_then(|id| {
            let area = self.workspace_area(self.workspace_of(id)?)?;
            let r = self.window_rect(id)?;
            Some((id, Rect::new(area.x + r.x, area.y + r.y, r.w, r.h)))
        });
        let Some((from, to)) = self.monitors.show(number) else {
            return;
        };
        // Дополнения: спрятать стол поверх, перенести закреплённые окна.
        let name = self.monitors.focused().map(|m| m.name.clone());
        let mut still = match &name {
            Some(name) => self.ext_workspace_switching(name, from, to),
            None => HashSet::new(),
        };
        if let Some((id, rect)) = dragged {
            self.carry_window(id, rect, to);
            still.insert(id);
        }
        // Вид дополнения закрывает стол (обзор): столы не едут, он сам
        // покажет смену по-своему.
        if !name.as_ref().is_some_and(|n| self.views.covers(n)) {
            self.slide(from, to, still);
        }
        self.hide_workspace(from);
        // Стол поверх, если его не спрятали, остаётся над новым.
        self.active = self.monitors.focused().map_or(to, |m| m.top());
        if let Some(monitor) = self.monitors.focused() {
            info!(
                "{}: стол {} ({})",
                monitor.name,
                number + 1,
                self.workspaces[to].layout
            );
        }
        self.focus_window(self.workspaces[self.active].focused);
        if let Some((id, _)) = dragged {
            let at = self.seat.get_pointer().unwrap().current_location();
            self.update_drop_hint(id, at);
        }
    }

    /// Окно, которое тащат, — на стол `to`, не отпуская: `rect` — где оно
    /// сейчас, в общих координатах. Закреплённое дополнение уже перенесло.
    fn carry_window(&mut self, id: WindowId, rect: Rect, to: usize) {
        let (Some(from), Some(area)) = (self.workspace_of(id), self.workspace_area(to)) else {
            return;
        };
        if from == to {
            return;
        }
        let info = self.info(id);
        let rect = Rect::new(rect.x - area.x, rect.y - area.y, rect.w, rect.h);
        let kind = self.with_workspace(from, |ws, env| ws.remove(id, env));
        self.with_workspace(to, |ws, env| ws.carry(&info, rect, kind, env));
        self.ext_window_left(id, from, false);
    }

    /// Монитор показывал стол `from`, теперь `to`: старый уезжает, новый
    /// въезжает. Окна старого запоминаются до того, как их уберут.
    fn slide(&mut self, from: usize, to: usize, still: HashSet<WindowId>) {
        let Some(monitor) = self
            .monitors
            .of_workspace(to)
            .and_then(|i| self.monitors.get(i))
        else {
            return;
        };
        let name = monitor.name.clone();
        // Стол закрыт видом (обзором): столы сменяет он сам, а своя смена
        // доигрывала бы рывком, когда он закроется.
        if self.views.covers(&name) {
            return;
        }
        let direction = if monitor.number_of(to) > monitor.number_of(from) {
            1.0
        } else {
            -1.0
        };
        let leaving = self
            .shown_windows(from)
            .filter_map(|w| Some((w.clone(), self.space.element_location(w)?)))
            .collect();
        let now = self.now();
        self.animator
            .switched(&name, leaving, still, direction, now);
    }

    /// Окно в фокусе — на стол `target` того же монитора. `follow` — стол
    /// открывается следом (`None` — как в `[workspaces]`). Дополнения
    /// узнают, что окно ушло: закреплённое открепляется.
    fn move_to_workspace(&mut self, target: Target, follow: Option<bool>) {
        let active = self.active;
        let Some(id) = self.workspaces[active].focused else {
            return;
        };
        let Some(number) = self.workspace_number(target) else {
            return;
        };
        let Some(&index) = self
            .monitors
            .focused()
            .and_then(|m| m.workspaces.get(number))
        else {
            return;
        };
        if index == active {
            return;
        }
        let info = self.info(id);
        let kind = self.with_workspace(active, |ws, env| ws.remove(id, env));
        self.with_workspace(index, |ws, env| ws.add(&info, env, kind));
        self.ext_window_left(id, active, false);
        // Стол виден на другом мониторе — окно появится там при раскладке.
        if self.monitors.of_workspace(index).is_none()
            && let Some(window) = self.windows.get(&id)
        {
            self.space.unmap_elem(window);
        }
        if follow.unwrap_or(self.workspace_config.follow) {
            self.switch_workspace(number);
            self.focus_window(Some(id));
        } else {
            self.focus_window(self.workspaces[active].focused);
        }
    }

    fn set_layout(&mut self, name: &str) {
        let active = self.active;
        if self.set_layout_on(active, name)
            && let Some(m) = self.monitors.focused()
        {
            let number = m.number_of(active).map_or(0, |n| n + 1);
            info!("{}:{number}: макет {name}", m.name);
        }
    }

    /// Макет стола `active` — `name`. `false` — макета не сделать.
    pub(crate) fn set_layout_on(&mut self, active: usize, name: &str) -> bool {
        let fresh = if self.workspaces[active].has_layout(name) {
            None
        } else {
            match self.registry.new_layout(name) {
                Ok(layout) => Some(layout),
                Err(e) => {
                    warn!("макет «{name}»: {e:#}");
                    return false;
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
        self.relayout();
        true
    }
}

/// Прямоугольник `r` с отступом `margin` со всех сторон; отступ не больше
/// четверти стороны.
fn inset(r: Rect, margin: i32) -> Rect {
    let m = margin.min(r.w / 4).min(r.h / 4).max(0);
    Rect::new(r.x + m, r.y + m, r.w - 2 * m, r.h - 2 * m)
}

/// Сообщить окну размер и состояние из раскладки. Пока окно не получило
/// первый configure, всё копится и уйдёт с ним.
/// Сказать окну, каким быть. `request` — у плавающего окна: какой размер
/// просить и тянут ли его за край.
pub fn configure(
    window: &Window,
    placement: &Placement,
    request: Option<(Option<Size>, bool)>,
    activated: bool,
    cover: Option<Cover>,
) {
    let Some(toplevel) = window.toplevel() else {
        return;
    };
    window.set_activated(activated);
    let (asked, resizing) = request.unwrap_or_default();
    toplevel.with_pending_state(|state| {
        state.size = placement.size.or(asked).map(|s| (s.w, s.h).into());
        if resizing {
            state.states.set(ToplevelState::Resizing);
        } else {
            state.states.unset(ToplevelState::Resizing);
        }
        for (kind, flag) in [
            (Cover::Fullscreen, ToplevelState::Fullscreen),
            (Cover::Maximized, ToplevelState::Maximized),
        ] {
            if cover == Some(kind) {
                state.states.set(flag);
            } else {
                state.states.unset(flag);
            }
        }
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

/// Наименьший и наибольший размер, которые просит окно (0 — не просит).
fn size_limits(window: &Window) -> (Size, Size) {
    let Some(toplevel) = window.toplevel() else {
        return Default::default();
    };
    with_states(toplevel.wl_surface(), |states| {
        let mut cached = states.cached_state.get::<SurfaceCachedState>();
        let current = cached.current();
        let (min, max) = (current.min_size, current.max_size);
        (Size::new(min.w, min.h), Size::new(max.w, max.h))
    })
}

/// Диалог (у окна есть родитель) или окно неизменного размера: в макете его
/// растянули бы, а оно для этого не сделано.
fn wants_to_float(window: &Window) -> bool {
    let Some(toplevel) = window.toplevel() else {
        return false;
    };
    if toplevel.parent().is_some() {
        return true;
    }
    with_states(toplevel.wl_surface(), |states| {
        let mut cached = states.cached_state.get::<SurfaceCachedState>();
        let current = cached.current();
        let (min, max) = (current.min_size, current.max_size);
        min.w > 0 && min.h > 0 && min == max
    })
}

#[derive(Default)]
pub struct ClientState {
    pub compositor_state: CompositorClientState,
    /// Какая программа: для `[permissions]`.
    pub identity: Identity,
    /// Человек разрешил снимать экран, пока программа не отключится.
    #[cfg(feature = "screencopy")]
    pub screen_granted: std::sync::atomic::AtomicBool,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}

    /// Отключение по ошибке протокола — в журнал: программа сама увидит
    /// только «обрыв канала», если писала в сокет раньше, чем прочла ошибку.
    fn disconnected(&self, _client_id: ClientId, reason: DisconnectReason) {
        let program = self.identity.executable().unwrap_or("?");
        match reason {
            DisconnectReason::ProtocolError(e) => warn!(
                "{program} отключён: ошибка протокола {} у {}@{}: {}",
                e.code, e.object_interface, e.object_id, e.message
            ),
            DisconnectReason::ConnectionClosed => debug!("{program} отключился"),
        }
    }
}

#[cfg(test)]
mod tests {
    use smithay::input::{Seat, SeatHandler, SeatState};
    use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;

    use super::*;

    struct Bare(SeatState<Bare>);

    impl SeatHandler for Bare {
        type KeyboardFocus = WlSurface;
        type PointerFocus = WlSurface;
        type TouchFocus = WlSurface;

        fn seat_state(&mut self) -> &mut SeatState<Self> {
            &mut self.0
        }
    }

    /// Раскладка с опечаткой не принимается, клавиатура остаётся с прежней.
    #[test]
    fn bad_layout_keeps_the_old_one() {
        let mut state = Bare(SeatState::new());
        let mut seat: Seat<Bare> = state.0.new_seat("test");
        let mut input = InputConfig {
            xkb_layout: "us,ru".into(),
            ..InputConfig::default()
        };
        let keyboard = seat.add_keyboard(xkb_config(&input), 300, 30).unwrap();
        let count = |state: &mut Bare| {
            keyboard.with_xkb_state(state, |context| {
                context.xkb().lock().unwrap().layouts().count()
            })
        };
        for bad in ["nosuch", "us,nosuch"] {
            input.xkb_layout = bad.into();
            let result = keyboard.set_xkb_config(&mut state, xkb_config(&input));
            assert!(result.is_err(), "{bad}");
            assert_eq!(count(&mut state), 2, "{bad}");
        }
    }
}
