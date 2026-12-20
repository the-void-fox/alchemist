//! Поверхности на экране: панели и всплывающие слои (wlr-layer-shell) и
//! обычные окна (xdg-shell). Wayland без winit, рисование на процессоре в
//! общий с композитором буфер, кадры — только когда что-то изменилось или
//! едет анимация, и не чаще, чем монитор их показывает.
//!
//! Программа ([`Program`]) открывает сколько угодно поверхностей, у каждой
//! свой [`Ui`]: панель на каждый монитор, лаунчер поверх всего. Ещё она
//! получает таймеры ([`Shell::after`]), сообщения из своих потоков
//! ([`Shell::sender`]) и знает мониторы ([`Shell::outputs`]). Простым
//! программам из одной поверхности хватает [`run_panel`] и [`run_window`].
//!
//! Клавиатуру панель получает по требованию: композитор отдаёт её, когда по
//! панели щёлкнули (или его сочетанием), и не отнимает у окон просто так.

mod dnd;
mod keys;

use std::{
    any::Any,
    time::{Duration, Instant},
};

use accesskit::{ActionHandler, ActionRequest, ActivationHandler, DeactivationHandler, TreeUpdate};
use anyhow::{Context, Result};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    data_device_manager::{DataDeviceManagerState, data_device::DataDevice},
    delegate_dispatch2, delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop, Interest, LoopHandle, Mode, PostAction, channel,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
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
use tracing::{debug, trace, warn};
use transmutatio::{Motion, Tween};
use vello_cpu::kurbo::Point;

use crate::{
    paint::Painter,
    theme::{Theme, ThemeSource},
    ui::Ui,
    widget::{Input, Key, Response},
};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

/// Поверхность программы: её номер, пока она открыта.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SurfaceId(u32);

/// Слой, на котором лежит поверхность: от обоев до всего поверх.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Обои.
    Background,
    /// Под окнами: виджеты рабочего стола.
    Bottom,
    /// Над окнами: панели.
    Top,
    /// Над всем, даже над окнами во весь экран: лаунчер, OSD.
    Overlay,
}

/// Как поверхность берёт клавиатуру.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardMode {
    /// Никогда: щелчок по панели не отнимает клавиатуру у окна.
    None,
    /// Когда по ней щёлкнули (или сочетанием композитора).
    OnDemand,
    /// Вся клавиатура — ей, пока она на экране: лаунчер, меню.
    Exclusive,
}

/// Края монитора, к которым прижата поверхность. Ни одного — по центру;
/// два противоположных — во всю длину между ними.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    pub top: bool,
    pub bottom: bool,
    pub left: bool,
    pub right: bool,
}

impl Edges {
    pub const NONE: Self = Self {
        top: false,
        bottom: false,
        left: false,
        right: false,
    };
    pub const ALL: Self = Self {
        top: true,
        bottom: true,
        left: true,
        right: true,
    };
    /// Полоса вдоль верхнего края.
    pub const TOP: Self = Self {
        top: true,
        bottom: false,
        left: true,
        right: true,
    };
    /// Полоса вдоль нижнего края.
    pub const BOTTOM: Self = Self {
        top: false,
        bottom: true,
        left: true,
        right: true,
    };

    fn anchor(self) -> Anchor {
        let mut anchor = Anchor::empty();
        for (on, edge) in [
            (self.top, Anchor::TOP),
            (self.bottom, Anchor::BOTTOM),
            (self.left, Anchor::LEFT),
            (self.right, Anchor::RIGHT),
        ] {
            if on {
                anchor |= edge;
            }
        }
        anchor
    }
}

/// Поверхность слоя (wlr-layer-shell): панель, лаунчер, обои.
#[derive(Clone, Debug)]
pub struct LayerSpec {
    /// Имя слоя: по нему композитор узнаёт панель (правила, анимации).
    pub namespace: String,
    pub level: Level,
    pub edges: Edges,
    /// Размер в логических точках; 0 — во всю длину между прижатыми краями.
    pub width: u32,
    pub height: u32,
    /// Сколько от края забрать у окон (панель); 0 — не забирать, -1 —
    /// лечь поверх чужих полей.
    pub exclusive: i32,
    /// Отступы от краёв: сверху, справа, снизу, слева.
    pub margin: [i32; 4],
    pub keyboard: KeyboardMode,
    /// Монитор по имени (DP-1); `None` — решит композитор, обычно тот, что
    /// в фокусе.
    pub output: Option<String>,
}

impl LayerSpec {
    /// Панель во всю ширину у верхнего или нижнего края.
    pub fn bar(namespace: &str, height: u32, bottom: bool) -> Self {
        Self {
            namespace: namespace.into(),
            level: Level::Top,
            edges: if bottom { Edges::BOTTOM } else { Edges::TOP },
            width: 0,
            height,
            exclusive: height as i32,
            margin: [0; 4],
            keyboard: KeyboardMode::None,
            output: None,
        }
    }

    /// Поверх всего, по центру монитора, с клавиатурой: лаунчер, меню.
    pub fn popup(namespace: &str, width: u32, height: u32) -> Self {
        Self {
            namespace: namespace.into(),
            level: Level::Overlay,
            edges: Edges::NONE,
            width,
            height,
            exclusive: -1,
            margin: [0; 4],
            keyboard: KeyboardMode::Exclusive,
            output: None,
        }
    }

    /// Под всеми окнами, на весь монитор, без клавиатуры: обои.
    pub fn wallpaper(namespace: &str) -> Self {
        Self {
            namespace: namespace.into(),
            level: Level::Background,
            edges: Edges::ALL,
            width: 0,
            height: 0,
            exclusive: -1,
            margin: [0; 4],
            keyboard: KeyboardMode::None,
            output: None,
        }
    }

    pub fn on(mut self, output: Option<String>) -> Self {
        self.output = output;
        self
    }
}

/// Где и какая панель: для [`run_panel`].
pub struct PanelSpec {
    /// Имя слоя: по нему композитор узнаёт панель (правила, анимации).
    pub namespace: String,
    /// Высота в логических точках.
    pub height: u32,
    /// Внизу экрана, иначе вверху.
    pub bottom: bool,
}

/// Окно программы: где и какого размера, решает композитор.
#[derive(Clone, Debug)]
pub struct WindowSpec {
    pub title: String,
    /// По нему композитор узнаёт программу (правила окон).
    pub app_id: String,
    /// Размер, если композитор не задаст свой.
    pub width: u32,
    pub height: u32,
}

/// Что открыть: слой или окно.
#[derive(Clone, Debug)]
pub enum Spec {
    Layer(LayerSpec),
    Window(WindowSpec),
}

/// Монитор, как его видит программа.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputInfo {
    /// Имя коннектора: DP-1, HDMI-A-1.
    pub name: String,
    /// Место в общем пространстве и размер, в логических точках.
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: i32,
}

/// Программа на поверхностях: что открыть и как отвечать. Всё, кроме
/// `start` и `response`, необязательно.
pub trait Program: 'static {
    /// Цикл событий готов: открыть поверхности. Мониторы, если надо, — в
    /// `outputs_changed`, он придёт, как только композитор их назовёт.
    fn start(&mut self, shell: &mut Shell);

    /// Виджет на поверхности `surface` что-то сообщил. Тема поменялась —
    /// приходит [`Response::ThemeChanged`] с пустым `id` каждой поверхности.
    fn response(&mut self, shell: &mut Shell, surface: SurfaceId, id: &str, response: Response);

    /// Клавиша на поверхности — раньше виджетов. `true` — программа её
    /// забрала, виджетам она не достанется (Escape, стрелки лаунчера).
    fn key(&mut self, _shell: &mut Shell, _surface: SurfaceId, _key: &Key) -> bool {
        false
    }

    /// Правая или средняя кнопка мыши: виджеты знают только левую.
    fn click(&mut self, _shell: &mut Shell, _surface: SurfaceId, _at: Point, _button: Button) {}

    /// Мониторы появились, пропали или поменялись.
    fn outputs_changed(&mut self, _shell: &mut Shell) {}

    /// Композитор закрыл поверхность (монитор отключили) или окно
    /// попросили закрыть. По умолчанию — закрыть её.
    fn closed(&mut self, shell: &mut Shell, surface: SurfaceId) {
        shell.close(surface);
    }

    /// Таймер из [`Shell::after`] сработал.
    fn timer(&mut self, _shell: &mut Shell, _token: u64) {}

    /// Сообщение из потока программы, через [`Shell::sender`].
    fn message(&mut self, _shell: &mut Shell, _message: Box<dyn Any + Send>) {}

    /// Файл, за которым просили следить ([`Shell::watch`]), поменялся.
    fn watched(&mut self, _shell: &mut Shell, _token: u64) {}
}

/// Кнопка мыши — для [`Program::click`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Right,
    Middle,
}

/// Отправить программе сообщение из другого потока.
pub type Sender = channel::Sender<Box<dyn Any + Send>>;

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

enum Access {
    Activate,
    Action(ActionRequest),
}

/// Одна поверхность: её виджеты и всё, что нужно, чтобы их рисовать.
struct View {
    id: SurfaceId,
    surface: Surface,
    ui: Ui,
    painter: Painter,
    configured: bool,
    width: u32,
    height: u32,
    scale: i32,
    /// Картинка устарела.
    dirty: bool,
    /// Ждём от композитора знака, что прошлый кадр показан.
    frame_pending: bool,
    /// Перерисовать только этот кусок (логические точки), если остальное
    /// цело (`dirty` нет): [`Shell::redraw_region`].
    region: Option<vello_cpu::kurbo::Rect>,
    /// Прошлый кадр — основа для перерисовки куска. Держится, только пока
    /// программа просит куски (`region_painter` есть).
    last: Vec<u8>,
    region_painter: Option<Painter>,
    scratch: Vec<u8>,
    /// Диктору — новое дерево, когда дойдут руки.
    access_stale: bool,
    access: accesskit_unix::Adapter,
    /// Отступы слоя от краёв; у окон их нет.
    margin: Option<Margin>,
}

/// Отступы слоя (сверху, справа, снизу, слева), которые могут ехать к
/// новым ([`Shell::slide_margin`]): с каждым кадром композитору уходят
/// нынешние.
struct Margin {
    sides: [Tween; 4],
    /// Что последним отдано слою.
    sent: [i32; 4],
    /// Едут: нужен следующий кадр, даже если картинка та же.
    sliding: bool,
}

impl Margin {
    fn at(margin: [i32; 4]) -> Self {
        Self {
            sides: margin.map(|m| Tween::new(f64::from(m))),
            sent: margin,
            sliding: false,
        }
    }

    /// Ехать к `margin` анимацией `motion`. Туда уже едут — ничего.
    fn go(&mut self, margin: [i32; 4], motion: &Motion, now: Duration) {
        let same = (self.sides.iter())
            .zip(margin)
            .all(|(side, to)| side.target() == f64::from(to));
        if same {
            return;
        }
        for (side, to) in self.sides.iter_mut().zip(margin) {
            side.go(f64::from(to), motion, now);
        }
        self.sliding = true;
    }

    /// Отступы к мгновению `now`: `Some` — не те, что отданы слою (их
    /// надо отдать). Доехали — `sliding` гаснет.
    fn step(&mut self, now: Duration) -> Option<[i32; 4]> {
        let at = self.sides.map(|t| t.value(now).round() as i32);
        let mut moving = false;
        for side in &mut self.sides {
            moving |= side.moving(now);
        }
        self.sliding = moving;
        (at != self.sent).then(|| {
            self.sent = at;
            at
        })
    }
}

impl View {
    /// Нужен кадр: картинка устарела или едут отступы.
    fn wants_frame(&self) -> bool {
        self.dirty || self.region.is_some() || self.margin.as_ref().is_some_and(|m| m.sliding)
    }

    /// Отдать слою отступы к мгновению `now`, если они едут.
    fn slide(&mut self, now: Duration) {
        if let (Surface::Layer(layer), Some(margin)) = (&self.surface, &mut self.margin)
            && margin.sliding
            && let Some([top, right, bottom, left]) = margin.step(now)
        {
            layer.set_margin(top, right, bottom, left);
        }
    }
}

/// Связь программы с композитором: поверхности, мышь, клавиатура,
/// мониторы, таймеры. Её получают методы [`Program`].
pub struct Shell {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    loop_handle: LoopHandle<'static, Shell>,
    qh: QueueHandle<Shell>,
    shm: Shm,
    pool: SlotPool,
    layer_shell: Option<LayerShell>,
    xdg_shell: Option<XdgShell>,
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
    views: Vec<View>,
    next_id: u32,
    /// Над какой поверхностью мышь и у какой клавиатура.
    pointer_on: Option<SurfaceId>,
    keyboard_on: Option<SurfaceId>,
    start: Instant,
    theme: Theme,
    /// Откуда тема, если программа меняет её на ходу.
    theme_source: Option<ThemeSource>,
    access_tx: channel::Sender<(SurfaceId, Access)>,
    messages: Sender,
    program: Option<Box<dyn Program>>,
    exit: bool,
}

/// Запустить программу и жить, пока она не позовёт [`Shell::exit`]. Тема
/// `theme` — для её виджетов; `source` — откуда брать новую, когда
/// поменяется любой её слой.
pub fn run(program: impl Program, theme: Theme, source: Option<ThemeSource>) -> Result<()> {
    let conn = Connection::connect_to_env().context("нет Wayland-дисплея")?;
    let (globals, queue) = registry_queue_init(&conn).context("реестр Wayland")?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<'static, Shell> = EventLoop::try_new()?;
    let loop_err = |e: &dyn std::fmt::Display| anyhow::anyhow!("цикл событий: {e}");
    WaylandSource::new(conn.clone(), queue)
        .insert(event_loop.handle())
        .map_err(|e| loop_err(&e))?;

    let compositor = CompositorState::bind(&globals, &qh).context("нет wl_compositor")?;
    let shm = Shm::bind(&globals, &qh).context("нет wl_shm")?;
    // В этом порядке байты RGBA лежат так же, как их рисует vello_cpu; нет —
    // переставим каналы сами.
    let format = if shm.formats().contains(&wl_shm::Format::Abgr8888) {
        wl_shm::Format::Abgr8888
    } else {
        wl_shm::Format::Argb8888
    };

    let (access_tx, access_rx) = channel::channel::<(SurfaceId, Access)>();
    event_loop
        .handle()
        .insert_source(access_rx, |event, _, shell| {
            if let channel::Event::Msg((id, message)) = event {
                shell.on_access(id, message);
            }
        })
        .map_err(|e| loop_err(&e))?;

    let (messages, messages_rx) = channel::channel::<Box<dyn Any + Send>>();
    event_loop
        .handle()
        .insert_source(messages_rx, |event, _, shell| {
            if let channel::Event::Msg(message) = event {
                shell.with_program(|program, shell| program.message(shell, message));
            }
        })
        .map_err(|e| loop_err(&e))?;

    // Тема на ходу: какой-то её слой поменяли — перечитать все.
    for watch in source.iter().flat_map(ThemeSource::watch) {
        event_loop
            .handle()
            .insert_source(
                Generic::new(watch, Interest::READ, Mode::Level),
                |_, watch, shell| {
                    if watch.as_ref().changed().unwrap_or(true) {
                        shell.reload_theme();
                    }
                    Ok(PostAction::Continue)
                },
            )
            .map_err(|e| loop_err(&e))?;
    }

    let mut shell = Shell {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        compositor,
        loop_handle: event_loop.handle(),
        qh: qh.clone(),
        pool: SlotPool::new(256 * 256 * 4, &shm).context("общая память")?,
        shm,
        layer_shell: LayerShell::bind(&globals, &qh).ok(),
        xdg_shell: XdgShell::bind(&globals, &qh).ok(),
        cursor_shapes: CursorShapeManager::bind(&globals, &qh).ok(),
        cursor_shape: None,
        press_serial: 0,
        data_devices: DataDeviceManagerState::bind(&globals, &qh).ok(),
        data_device: None,
        dnd: dnd::State::default(),
        pointer: None,
        keyboard: None,
        mods: Modifiers::default(),
        key_serial: 0,
        format,
        views: Vec::new(),
        next_id: 0,
        pointer_on: None,
        keyboard_on: None,
        start: Instant::now(),
        theme,
        theme_source: source,
        access_tx,
        messages,
        program: Some(Box::new(program)),
        exit: false,
    };

    shell.with_program(|program, shell| program.start(shell));
    while !shell.exit {
        event_loop.dispatch(None, &mut shell)?;
        shell.flush();
    }
    Ok(())
}

/// Открыть панель и жить до её закрытия.
pub fn run_panel(spec: PanelSpec, ui: Ui, on: OnResponse) -> Result<()> {
    let spec = Spec::Layer(LayerSpec {
        keyboard: KeyboardMode::OnDemand,
        ..LayerSpec::bar(&spec.namespace, spec.height, spec.bottom)
    });
    run_single(spec, ui, on)
}

/// Открыть окно и жить до его закрытия.
pub fn run_window(spec: WindowSpec, ui: Ui, on: OnResponse) -> Result<()> {
    run_single(Spec::Window(spec), ui, on)
}

/// Обработчик того, что сообщили виджеты: `(ui, id, что)`.
pub type OnResponse = Box<dyn FnMut(&mut Ui, &str, Response)>;

fn run_single(spec: Spec, mut ui: Ui, on: OnResponse) -> Result<()> {
    let source = ui.take_source();
    let theme = ui.theme.clone();
    let single = Single {
        spec: Some((spec, ui)),
        on,
    };
    run(single, theme, source)
}

/// Программа из одной поверхности: закрыли её — конец.
struct Single {
    spec: Option<(Spec, Ui)>,
    on: OnResponse,
}

impl Program for Single {
    fn start(&mut self, shell: &mut Shell) {
        if let Some((spec, ui)) = self.spec.take()
            && let Err(e) = shell.open(spec, ui)
        {
            warn!("{e:#}");
            shell.exit();
        }
    }

    fn response(&mut self, shell: &mut Shell, surface: SurfaceId, id: &str, response: Response) {
        if let Some(ui) = shell.ui(surface) {
            (self.on)(ui, id, response);
        }
    }

    fn closed(&mut self, shell: &mut Shell, _: SurfaceId) {
        shell.exit();
    }
}

impl Shell {
    /// Время с запуска: для анимаций виджетов.
    pub fn now(&self) -> Duration {
        self.start.elapsed()
    }

    /// Тема, какая сейчас: для `Ui::new` новых поверхностей.
    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    /// Закончить: цикл событий выйдет, поверхности закроются.
    pub fn exit(&mut self) {
        self.exit = true;
    }

    /// Мониторы, которые композитор уже назвал.
    pub fn outputs(&self) -> Vec<OutputInfo> {
        self.outputs
            .outputs()
            .filter_map(|o| {
                let info = self.outputs.info(&o)?;
                let (x, y) = info.logical_position.unwrap_or(info.location);
                let (width, height) = info.logical_size.unwrap_or_default();
                Some(OutputInfo {
                    name: info.name?,
                    x,
                    y,
                    width,
                    height,
                    scale: info.scale_factor,
                })
            })
            .collect()
    }

    /// Отправлять программе сообщения из своих потоков: придут в
    /// [`Program::message`].
    pub fn sender(&self) -> Sender {
        self.messages.clone()
    }

    /// Через `delay` позвать [`Program::timer`] с `token`. Один раз; нужно
    /// ещё — завести снова.
    pub fn after(&mut self, delay: Duration, token: u64) {
        let inserted =
            self.loop_handle
                .insert_source(Timer::from_duration(delay), move |_, _, shell| {
                    shell.with_program(|program, shell| program.timer(shell, token));
                    TimeoutAction::Drop
                });
        if let Err(e) = inserted {
            warn!("таймер: {e}");
        }
    }

    /// Следить за файлом: поменяется — позвать [`Program::watched`] с
    /// `token`.
    pub fn watch(&mut self, watch: sal::Watch, token: u64) {
        let inserted = self.loop_handle.insert_source(
            Generic::new(watch, Interest::READ, Mode::Level),
            move |_, watch, shell| {
                if watch.as_ref().changed().unwrap_or(true) {
                    shell.with_program(|program, shell| program.watched(shell, token));
                }
                Ok(PostAction::Continue)
            },
        );
        if let Err(e) = inserted {
            warn!("следить за файлом: {e}");
        }
    }

    /// Положить текст в буфер обмена: от имени поверхности, у которой
    /// клавиатура. Держится, пока программа жива.
    pub fn copy_text(&mut self, text: String) {
        self.copy(text);
    }

    /// Открыть поверхность с виджетами `ui`.
    pub fn open(&mut self, spec: Spec, ui: Ui) -> Result<SurfaceId> {
        let id = SurfaceId(self.next_id);
        self.next_id += 1;
        let wl_surface = self.compositor.create_surface(&self.qh);
        let (surface, width, height, margin) = match spec {
            Spec::Layer(spec) => {
                let shell = (self.layer_shell.as_ref())
                    .context("композитор не умеет панели (layer-shell)")?;
                let output = spec.output.as_ref().and_then(|name| {
                    let found = self.outputs.outputs().find(|o| {
                        self.outputs
                            .info(o)
                            .and_then(|i| i.name)
                            .is_some_and(|n| &n == name)
                    });
                    if found.is_none() {
                        warn!("монитора {name} нет — пусть выберет композитор");
                    }
                    found
                });
                let level = match spec.level {
                    Level::Background => Layer::Background,
                    Level::Bottom => Layer::Bottom,
                    Level::Top => Layer::Top,
                    Level::Overlay => Layer::Overlay,
                };
                let layer = shell.create_layer_surface(
                    &self.qh,
                    wl_surface,
                    level,
                    Some(spec.namespace.clone()),
                    output.as_ref(),
                );
                layer.set_anchor(spec.edges.anchor());
                layer.set_size(spec.width, spec.height);
                layer.set_exclusive_zone(spec.exclusive);
                let [top, right, bottom, left] = spec.margin;
                layer.set_margin(top, right, bottom, left);
                layer.set_keyboard_interactivity(match spec.keyboard {
                    KeyboardMode::None => KeyboardInteractivity::None,
                    KeyboardMode::OnDemand => KeyboardInteractivity::OnDemand,
                    KeyboardMode::Exclusive => KeyboardInteractivity::Exclusive,
                });
                layer.commit();
                let margin = Margin::at(spec.margin);
                (Surface::Layer(layer), spec.width, spec.height, Some(margin))
            }
            Spec::Window(spec) => {
                let xdg =
                    (self.xdg_shell.as_ref()).context("композитор не умеет окна (xdg-shell)")?;
                // Рамку и заголовок — композитору, если он их рисует.
                let window =
                    xdg.create_window(wl_surface, WindowDecorations::RequestServer, &self.qh);
                window.set_title(spec.title);
                window.set_app_id(spec.app_id);
                window.set_min_size(Some((160, 80)));
                window.commit();
                (Surface::Window(window), spec.width, spec.height, None)
            }
        };
        let access = accesskit_unix::Adapter::new(
            Activation(self.access_tx.clone(), id),
            Actions(self.access_tx.clone(), id),
            Deactivation,
        );
        self.views.push(View {
            id,
            surface,
            ui,
            painter: Painter::new(),
            configured: false,
            width,
            height,
            scale: 1,
            dirty: true,
            frame_pending: false,
            region: None,
            last: Vec::new(),
            region_painter: None,
            scratch: Vec::new(),
            access_stale: true,
            access,
            margin,
        });
        Ok(id)
    }

    /// Закрыть поверхность. Уже закрытую — ничего.
    pub fn close(&mut self, id: SurfaceId) {
        self.views.retain(|v| v.id != id);
        if self.pointer_on == Some(id) {
            self.pointer_on = None;
        }
        if self.keyboard_on == Some(id) {
            self.keyboard_on = None;
        }
    }

    /// Открыта ли ещё поверхность.
    pub fn is_open(&self, id: SurfaceId) -> bool {
        self.views.iter().any(|v| v.id == id)
    }

    /// Виджеты поверхности, чтобы поменять: она перерисуется.
    pub fn ui(&mut self, id: SurfaceId) -> Option<&mut Ui> {
        let view = self.views.iter_mut().find(|v| v.id == id)?;
        view.dirty = true;
        view.access_stale = true;
        Some(&mut view.ui)
    }

    /// Виджеты поверхности — не помечая её устаревшей: узнать что-то у
    /// виджета, ничего не перерисовывая.
    pub fn peek(&mut self, id: SurfaceId) -> Option<&mut Ui> {
        self.views
            .iter_mut()
            .find(|v| v.id == id)
            .map(|v| &mut v.ui)
    }

    /// Перерисовать только кусок поверхности `rect` (логические точки), а
    /// остальное оставить, как в прошлом кадре: для обоев, где движется
    /// круг посреди неподвижного экрана. Композитору отдаётся тоже только
    /// кусок. Пока программа так делает, поверхность держит копию прошлого
    /// кадра; если с тех пор поменялось что-то ещё, кадр рисуется целиком.
    pub fn redraw_region(&mut self, id: SurfaceId, rect: vello_cpu::kurbo::Rect) {
        let Some(view) = self.view_mut(id) else {
            return;
        };
        view.region_painter.get_or_insert_with(Painter::new);
        view.region = Some(view.region.map_or(rect, |r| r.union(rect)));
    }

    /// Новый размер поверхности слоя, в логических точках.
    pub fn resize(&mut self, id: SurfaceId, width: u32, height: u32) {
        let Some(view) = self.view_mut(id) else {
            return;
        };
        if let Surface::Layer(layer) = &view.surface
            && (view.width, view.height) != (width, height)
        {
            layer.set_size(width, height);
            layer.commit();
        }
    }

    /// Сдвинуть слой от края сразу: отступы сверху, справа, снизу, слева.
    pub fn set_margin(&mut self, id: SurfaceId, margin: [i32; 4]) {
        let Some(view) = self.view_mut(id) else {
            return;
        };
        if let Surface::Layer(layer) = &view.surface {
            view.margin = Some(Margin::at(margin));
            let [top, right, bottom, left] = margin;
            layer.set_margin(top, right, bottom, left);
            layer.commit();
        }
    }

    /// Сдвинуть слой от края плавно, анимацией `motion` (уведомления
    /// съезжают, когда соседнее закрылось): отступы меняются с каждым
    /// кадром, картинка при этом не перерисовывается. Выключенная анимация
    /// — сразу.
    pub fn slide_margin(&mut self, id: SurfaceId, margin: [i32; 4], motion: &Motion) {
        let now = self.now();
        let Some(view) = self.view_mut(id) else {
            return;
        };
        // Первый шаг — после этого витка цикла (`flush`), дальше — по кадрам.
        if let Some(m) = &mut view.margin {
            m.go(margin, motion, now);
        }
    }

    /// Логический размер поверхности, какой дал композитор.
    pub fn size(&self, id: SurfaceId) -> Option<(u32, u32)> {
        let view = self.views.iter().find(|v| v.id == id)?;
        Some((view.width, view.height))
    }

    fn view_mut(&mut self, id: SurfaceId) -> Option<&mut View> {
        self.views.iter_mut().find(|v| v.id == id)
    }

    fn view_of(&self, surface: &wl_surface::WlSurface) -> Option<SurfaceId> {
        self.views
            .iter()
            .find(|v| v.surface.wl_surface() == surface)
            .map(|v| v.id)
    }

    /// Позвать программу: на время вызова она вне `Shell`, чтобы получить
    /// его целиком.
    fn with_program(&mut self, f: impl FnOnce(&mut dyn Program, &mut Shell)) {
        if let Some(mut program) = self.program.take() {
            f(program.as_mut(), self);
            self.program = Some(program);
        }
    }

    /// Собрать тему из слоёв заново. Сломанная — остаётся прежняя.
    fn reload_theme(&mut self) {
        let Some(source) = &self.theme_source else {
            return;
        };
        let theme = match source.load() {
            Ok(theme) => theme,
            Err(e) => {
                warn!("тема осталась прежней: {e:#}");
                return;
            }
        };
        self.theme = theme.clone();
        let mut changed = Vec::new();
        for view in &mut self.views {
            if view.ui.set_theme(theme.clone()) {
                view.dirty = true;
                changed.push(view.id);
            }
        }
        for id in changed {
            self.with_program(|program, shell| {
                program.response(shell, id, "", Response::ThemeChanged);
            });
        }
    }

    /// После каждого витка цикла: нарисовать устаревшее, обновить диктору.
    fn flush(&mut self) {
        let now = self.now();
        for i in 0..self.views.len() {
            let view = &mut self.views[i];
            if view.access_stale {
                view.access_stale = false;
                let ui = &mut view.ui;
                view.access.update_if_active(|| ui.access_tree(now));
            }
            if view.wants_frame() && !view.frame_pending {
                self.draw(i);
            }
        }
    }

    fn draw(&mut self, index: usize) {
        let now = self.now();
        let view = &mut self.views[index];
        if !view.configured || view.width == 0 || view.height == 0 {
            return;
        }
        view.slide(now);
        if !view.dirty && view.region.is_none() {
            // Едут только отступы: картинка та же, композитору — новые
            // отступы и просьба сказать, когда показан кадр.
            let surface = view.surface.wl_surface();
            surface.frame(&self.qh, FrameCallbackData(surface.clone()));
            view.surface.commit();
            view.frame_pending = true;
            return;
        }
        if !view.dirty {
            return self.draw_region(index);
        }
        view.region = None;
        let (w, h) = (
            view.width as i32 * view.scale,
            view.height as i32 * view.scale,
        );
        let (buffer, canvas) = match self.pool.create_buffer(w, h, w * 4, self.format) {
            Ok(b) => b,
            Err(e) => {
                warn!("буфер {w}×{h}: {e}");
                return;
            }
        };
        view.ui
            .resize(f64::from(view.width), f64::from(view.height));
        view.painter
            .begin(w as u16, h as u16, f64::from(view.scale));
        view.ui.paint(&mut view.painter, now);
        view.painter.finish(canvas);
        if self.format == wl_shm::Format::Argb8888 {
            for px in canvas.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
        }
        if view.region_painter.is_some() {
            view.last.clear();
            view.last.extend_from_slice(canvas);
        }
        let surface = view.surface.wl_surface();
        surface.damage_buffer(0, 0, w, h);
        surface.frame(&self.qh, FrameCallbackData(surface.clone()));
        if let Err(e) = buffer.attach_to(surface) {
            warn!("буфер не прикрепить: {e}");
        }
        view.surface.commit();
        view.frame_pending = true;
        view.ui.committed(self.start.elapsed());
        view.dirty = view.ui.animating(now);
        // Проверить анимацию появления: `RUST_LOG=mercurius::shell=trace`.
        trace!(
            id = ?view.id,
            at = now.as_millis() as u64,
            shown = view.ui.revealed(now),
            took = (self.start.elapsed() - now).as_millis() as u64,
            "кадр"
        );
    }

    /// Кусок кадра поверх прошлого: см. [`Shell::redraw_region`].
    fn draw_region(&mut self, index: usize) {
        let now = self.now();
        let view = &mut self.views[index];
        let Some(region) = view.region.take() else {
            return;
        };
        let s = view.scale;
        let (w, h) = (view.width as i32 * s, view.height as i32 * s);
        if view.last.len() != (w * h * 4) as usize {
            // Основы нет (первый кадр, новый размер) — целиком.
            view.dirty = true;
            return self.draw(index);
        }
        let sf = f64::from(s);
        let x0 = ((region.x0 * sf).floor() as i32).clamp(0, w);
        let y0 = ((region.y0 * sf).floor() as i32).clamp(0, h);
        let x1 = ((region.x1 * sf).ceil() as i32).clamp(0, w);
        let y1 = ((region.y1 * sf).ceil() as i32).clamp(0, h);
        let (rw, rh) = (x1 - x0, y1 - y0);
        if rw <= 0 || rh <= 0 {
            return;
        }
        let (buffer, canvas) = match self.pool.create_buffer(w, h, w * 4, self.format) {
            Ok(b) => b,
            Err(e) => {
                warn!("буфер {w}×{h}: {e}");
                return;
            }
        };
        canvas.copy_from_slice(&view.last);
        let painter = view.region_painter.get_or_insert_with(Painter::new);
        painter.begin_region(rw as u16, rh as u16, sf, (f64::from(x0), f64::from(y0)));
        view.ui.paint(painter, now);
        view.scratch.resize((rw * rh * 4) as usize, 0);
        painter.finish(&mut view.scratch);
        if self.format == wl_shm::Format::Argb8888 {
            for px in view.scratch.chunks_exact_mut(4) {
                px.swap(0, 2);
            }
        }
        let row = (rw * 4) as usize;
        for y in 0..rh as usize {
            let src = &view.scratch[y * row..][..row];
            let at = ((y0 as usize + y) * w as usize + x0 as usize) * 4;
            canvas[at..at + row].copy_from_slice(src);
            view.last[at..at + row].copy_from_slice(src);
        }
        let surface = view.surface.wl_surface();
        surface.damage_buffer(x0, y0, rw, rh);
        surface.frame(&self.qh, FrameCallbackData(surface.clone()));
        if let Err(e) = buffer.attach_to(surface) {
            warn!("буфер не прикрепить: {e}");
        }
        view.surface.commit();
        view.frame_pending = true;
        view.ui.committed(self.start.elapsed());
        view.dirty = view.ui.animating(now);
    }

    /// Виджеты поверхности что-то сообщили: программе — разобраться,
    /// диктору — новое дерево, на экран — новый кадр.
    fn handle(&mut self, id: SurfaceId, responses: Vec<(String, Response)>) {
        let any = !responses.is_empty();
        for (widget, response) in responses {
            self.with_program(|program, shell| program.response(shell, id, &widget, response));
        }
        let now = self.now();
        if let Some(view) = self.view_mut(id) {
            view.access_stale |= any;
            view.dirty |= any || view.ui.animating(now);
        }
    }

    /// Клавиша нажата или повторяется, пока её держат.
    fn on_key(&mut self, event: KeyEvent) {
        let Some(id) = self.keyboard_on else {
            return;
        };
        let key = keys::key(&event, &self.mods);
        let mut taken = false;
        self.with_program(|program, shell| taken = program.key(shell, id, &key));
        if taken {
            return;
        }
        let now = self.now();
        let Some(view) = self.view_mut(id) else {
            return;
        };
        let responses = view.ui.key(&key, now);
        let copy = view.ui.take_copy();
        let paste = view.ui.take_paste();
        // Фокус мог перейти — диктору новое дерево.
        view.access_stale = true;
        view.dirty = true;
        self.handle(id, responses);
        if let Some(text) = copy {
            self.copy(text);
        }
        if let Some(target) = paste {
            self.paste(id, target);
        }
    }

    fn data_device(&mut self, qh: &QueueHandle<Self>, seat: &wl_seat::WlSeat) {
        if self.data_device.is_none() {
            self.data_device = self
                .data_devices
                .as_ref()
                .map(|m| m.get_data_device(qh, seat));
        }
    }

    fn on_access(&mut self, id: SurfaceId, message: Access) {
        let now = self.now();
        let Some(view) = self.view_mut(id) else {
            return;
        };
        match message {
            Access::Activate => view.access_stale = true,
            Access::Action(request) => {
                let responses: Vec<_> = view.ui.access_action(&request, now).into_iter().collect();
                view.dirty = true;
                self.handle(id, responses);
            }
        }
    }
}

// Дерево доступности строится в потоке программы: AccessKit зовёт эти
// обработчики из своего, они только передают просьбу.
struct Activation(channel::Sender<(SurfaceId, Access)>, SurfaceId);
struct Actions(channel::Sender<(SurfaceId, Access)>, SurfaceId);
struct Deactivation;

impl ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        let _ = self.0.send((self.1, Access::Activate));
        None
    }
}

impl ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) {
        let _ = self.0.send((self.1, Access::Action(request)));
    }
}

impl DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {}
}

impl CompositorHandler for Shell {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        let Some(view) = self
            .views
            .iter_mut()
            .find(|v| v.surface.wl_surface() == surface)
        else {
            return;
        };
        if factor != view.scale {
            view.scale = factor.max(1);
            view.surface.wl_surface().set_buffer_scale(view.scale);
            view.dirty = true;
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

    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        let Some(index) = self
            .views
            .iter()
            .position(|v| v.surface.wl_surface() == surface)
        else {
            return;
        };
        self.views[index].frame_pending = false;
        if self.views[index].wants_frame() {
            self.draw(index);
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

impl OutputHandler for Shell {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.with_program(|program, shell| program.outputs_changed(shell));
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.with_program(|program, shell| program.outputs_changed(shell));
    }
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.with_program(|program, shell| program.outputs_changed(shell));
    }
}

impl LayerShellHandler for Shell {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        let Some(id) = self.view_of(layer.wl_surface()) else {
            return;
        };
        debug!(?id, "композитор закрыл слой");
        self.with_program(|program, shell| program.closed(shell, id));
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let Some(view) = self
            .views
            .iter_mut()
            .find(|v| v.surface.wl_surface() == layer.wl_surface())
        else {
            return;
        };
        let (w, h) = configure.new_size;
        let size = (
            if w > 0 { w } else { view.width },
            if h > 0 { h } else { view.height },
        );
        // Тот же размер — картинка цела. Композитор присылает configure и
        // на каждый сдвиг отступов: перерисовывать на каждый — лишние
        // кадры не в такт монитору.
        let first = !view.configured;
        view.configured = true;
        if first || size != (view.width, view.height) {
            (view.width, view.height) = size;
            view.dirty = true;
            view.frame_pending = false;
        }
    }
}

impl WindowHandler for Shell {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, window: &Window) {
        let Some(id) = self.view_of(window.wl_surface()) else {
            return;
        };
        self.with_program(|program, shell| program.closed(shell, id));
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        window: &Window,
        configure: WindowConfigure,
        _: u32,
    ) {
        let Some(view) = self
            .views
            .iter_mut()
            .find(|v| v.surface.wl_surface() == window.wl_surface())
        else {
            return;
        };
        // Размера нет — решать нам: остаётся прежний.
        if let Some(w) = configure.new_size.0 {
            view.width = w.get();
        }
        if let Some(h) = configure.new_size.1 {
            view.height = h.get();
        }
        view.configured = true;
        view.dirty = true;
        view.frame_pending = false;
    }
}

impl SeatHandler for Shell {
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
                Box::new(|shell, _, event| shell.on_key(event)),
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
            if let Some(id) = self.keyboard_on.take()
                && let Some(view) = self.view_mut(id)
            {
                view.ui.keyboard_focus(false, now);
                view.dirty = true;
            }
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for Shell {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        let now = self.now();
        for event in events {
            let Some(id) = self.view_of(&event.surface) else {
                continue;
            };
            let at = Point::new(event.position.0, event.position.1);
            let input = match event.kind {
                PointerEventKind::Enter { serial } => {
                    if let Some(shape) = &self.cursor_shape {
                        shape.set_shape(serial, Shape::Default);
                    }
                    self.pointer_on = Some(id);
                    Input::Enter(at)
                }
                PointerEventKind::Leave { .. } => {
                    if self.pointer_on == Some(id) {
                        self.pointer_on = None;
                    }
                    Input::Leave
                }
                PointerEventKind::Motion { .. } => Input::Move(at),
                PointerEventKind::Press { button, serial, .. } if button == BTN_LEFT => {
                    self.press_serial = serial;
                    Input::Press(at)
                }
                PointerEventKind::Release { button, .. } if button == BTN_LEFT => {
                    Input::Release(at)
                }
                PointerEventKind::Press { button, .. }
                    if button == BTN_RIGHT || button == BTN_MIDDLE =>
                {
                    let button = if button == BTN_RIGHT {
                        Button::Right
                    } else {
                        Button::Middle
                    };
                    self.with_program(|program, shell| program.click(shell, id, at, button));
                    continue;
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
            let Some(view) = self.view_mut(id) else {
                continue;
            };
            let responses = view.ui.pointer(input, now);
            let drag = view.ui.take_drag();
            view.dirty |= view.ui.pointer_changed();
            self.handle(id, responses);
            if let Some(drag) = drag {
                self.start_drag(qh, id, drag);
            }
        }
    }
}

impl KeyboardHandler for Shell {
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
        let Some(id) = self.view_of(surface) else {
            return;
        };
        self.key_serial = serial;
        self.keyboard_on = Some(id);
        let now = self.now();
        if let Some(view) = self.view_mut(id) {
            view.ui.keyboard_focus(true, now);
            view.access_stale = true;
            view.dirty = true;
        }
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        surface: &wl_surface::WlSurface,
        _: u32,
    ) {
        let Some(id) = self.view_of(surface) else {
            return;
        };
        if self.keyboard_on == Some(id) {
            self.keyboard_on = None;
        }
        let now = self.now();
        if let Some(view) = self.view_mut(id) {
            view.ui.keyboard_focus(false, now);
            view.access_stale = true;
            view.dirty = true;
        }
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

impl ShmHandler for Shell {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Shell {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_registry!(Shell);
delegate_dispatch2!(Shell);

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn margin_slides_frame_by_frame() {
        let motion = Motion::default();
        let length = motion.length();
        let mut m = Margin::at([12, 12, 0, 12]);
        m.go([12, 12, 0, 12], &motion, Duration::ZERO);
        assert!(!m.sliding, "уже на месте");
        m.go([120, 12, 0, 12], &motion, Duration::ZERO);
        assert!(m.sliding);
        let [top, ..] = m.step(length / 2).expect("сдвинулся");
        assert!(top > 12 && top < 120, "на середине — {top}");
        assert!(m.sliding);
        assert_eq!(m.step(length), Some([120, 12, 0, 12]));
        assert!(!m.sliding, "доехал");
        assert_eq!(m.step(length + 20 * MS), None);
    }

    #[test]
    fn margin_jumps_when_motion_is_off() {
        let off = Motion {
            enabled: false,
            ..Motion::default()
        };
        let mut m = Margin::at([12, 12, 0, 12]);
        m.go([120, 12, 0, 12], &off, Duration::ZERO);
        assert_eq!(m.step(Duration::ZERO), Some([120, 12, 0, 12]));
        assert!(!m.sliding);
    }
}
