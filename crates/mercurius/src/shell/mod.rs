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
//!
//! Меню — всплывающие поверхности (xdg_popup, [`PopupSpec`]) от панели или
//! от другого всплывающего (подменю): композитор ставит их у якоря и сам
//! двигает от края монитора. С захватом ввода клавиатура у верхнего из них,
//! а щелчок мимо закрывает всю цепочку — программа узнаёт об этом в
//! [`Program::closed`].
//!
//! Экран блокировки (ext-session-lock): программа просит запереть сеанс
//! ([`Shell::lock_session`]), композитор прячет всё и отвечает
//! [`Program::locked`]; поверхности блокировки ([`LockSpec`]) — по одной на
//! монитор, клавиатура и мышь — только им. Отпирает только
//! [`Shell::unlock_session`]: программа упала — сеанс остаётся запертым.

#[cfg(feature = "accessibility")]
mod access;
#[cfg(not(feature = "accessibility"))]
#[path = "access_off.rs"]
mod access;
mod dnd;
mod keys;

use std::{
    any::Any,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData, Region},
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
        protocols::{
            wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
                Shape, WpCursorShapeDeviceV1,
            },
            xdg::shell::client::xdg_positioner,
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keymap, Keysym, Modifiers, RawModifiers},
        pointer::{
            PointerEvent, PointerEventKind, PointerHandler, cursor_shape::CursorShapeManager,
        },
    },
    session_lock::{
        SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface,
        SessionLockSurfaceConfigure,
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        xdg::{
            XdgPositioner, XdgShell, XdgSurface,
            popup::{Popup, PopupConfigure, PopupHandler},
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
    shm::{
        Shm, ShmHandler,
        slot::{Buffer, SlotPool},
    },
};
use tracing::{debug, trace, warn};
use transmutatio::{Motion, Tween};
use vello_cpu::kurbo::{Point, Rect};

use crate::{
    paint::{Painter, Pass},
    theme::{Theme, ThemeSource},
    ui::Ui,
    widget::{Input, Key, Response, Scroll},
};

pub use keys::short_layout;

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

impl KeyboardMode {
    fn interactivity(self) -> KeyboardInteractivity {
        match self {
            KeyboardMode::None => KeyboardInteractivity::None,
            KeyboardMode::OnDemand => KeyboardInteractivity::OnDemand,
            KeyboardMode::Exclusive => KeyboardInteractivity::Exclusive,
        }
    }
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

/// С какой стороны якоря встаёт всплывающее. Места не хватает —
/// композитор переносит его на другую сторону или сдвигает вдоль края.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Под якорем, по его середине: меню панели вверху экрана.
    Below,
    /// Над якорем, по середине: меню панели внизу.
    Above,
    /// Справа, вровень с верхом якоря: подменю.
    Right,
    /// Слева, вровень с верхом.
    Left,
}

/// Всплывающая поверхность (xdg_popup) от другой поверхности программы:
/// меню от панели, подменю от меню. Где именно она встанет, решает
/// композитор: у якоря, с нужной стороны, не уходя за край монитора.
#[derive(Clone, Debug)]
pub struct PopupSpec {
    /// Родитель: слой, окно или другое всплывающее.
    pub parent: SurfaceId,
    /// Прямоугольник на родителе (его логические точки), у которого
    /// встать: ячейка панели, пункт меню.
    pub anchor: Rect,
    pub side: Side,
    /// Размер поверхности в логических точках, с полями под тень.
    pub width: u32,
    pub height: u32,
    /// Сдвиг от места у якоря, точки: зазор от панели, выравнивание
    /// подменю по пункту.
    pub offset: (i32, i32),
    /// Поля по краям под тень: к якорю композитор прикладывает то, что
    /// внутри них, и щелчок по ним уходит мимо поверхности.
    pub shadow: u32,
    /// Захватить ввод (меню): клавиатура — ей, щелчок мимо закрывает её и
    /// всех её родителей-всплывающих с захватом.
    pub grab: bool,
}

/// Поверхность блокировки на мониторе: только когда сеанс заперт или
/// запирается ([`Shell::lock_session`]). Размер — весь монитор, его задаёт
/// композитор.
#[derive(Clone, Debug)]
pub struct LockSpec {
    /// Монитор по имени (DP-1).
    pub output: String,
}

/// Что открыть: слой, окно, всплывающее или поверхность блокировки.
#[derive(Clone, Debug)]
pub enum Spec {
    Layer(LayerSpec),
    Window(WindowSpec),
    Popup(PopupSpec),
    Lock(LockSpec),
}

/// Как сказать композитору, где поставить всплывающее: всё для
/// xdg_positioner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Placement {
    /// Якорь: x, y, ширина, высота — от начала содержимого родителя.
    rect: (i32, i32, i32, i32),
    anchor: xdg_positioner::Anchor,
    gravity: xdg_positioner::Gravity,
    adjust: xdg_positioner::ConstraintAdjustment,
    offset: (i32, i32),
    /// Размер содержимого, без полей под тень.
    size: (i32, i32),
}

/// Какие поверхности закрыть сразу перед новым меню с захватом: гаснущие
/// с захватом, верхние раньше. `views` — номер, захват, гаснет ли.
fn fading_grabs(views: impl DoubleEndedIterator<Item = (SurfaceId, bool, bool)>) -> Vec<SurfaceId> {
    views
        .rev()
        .filter(|&(_, grab, closing)| grab && closing)
        .map(|(id, ..)| id)
        .collect()
}

impl Placement {
    /// `origin` — где у родителя начинается содержимое (поля под тень у
    /// всплывающего, ноль у слоя): якорь композитор считает от него.
    fn new(spec: &PopupSpec, origin: i32) -> Self {
        use xdg_positioner::{Anchor as A, ConstraintAdjustment as C, Gravity as G};
        let r = spec.anchor;
        let (x0, y0) = (r.x0.floor() as i32, r.y0.floor() as i32);
        let (x1, y1) = (r.x1.ceil() as i32, r.y1.ceil() as i32);
        let rect = (x0 - origin, y0 - origin, (x1 - x0).max(1), (y1 - y0).max(1));
        let (anchor, gravity, adjust) = match spec.side {
            Side::Below => (A::Bottom, G::Bottom, C::SlideX | C::FlipY | C::SlideY),
            Side::Above => (A::Top, G::Top, C::SlideX | C::FlipY | C::SlideY),
            Side::Right => (
                A::TopRight,
                G::BottomRight,
                C::FlipX | C::SlideX | C::SlideY,
            ),
            Side::Left => (A::TopLeft, G::BottomLeft, C::FlipX | C::SlideX | C::SlideY),
        };
        let s = 2 * spec.shadow as i32;
        Self {
            rect,
            anchor,
            gravity,
            adjust,
            offset: spec.offset,
            size: (
                (spec.width as i32 - s).max(1),
                (spec.height as i32 - s).max(1),
            ),
        }
    }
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

    /// Окну дали другой размер (плитка, половина экрана): [`Ui::size`] уже
    /// новый, кадра с ним ещё не было — можно пересобрать содержимое под
    /// новую ширину.
    fn resized(&mut self, _shell: &mut Shell, _surface: SurfaceId) {}

    /// Композитор закрыл поверхность (монитор отключили), окно попросили
    /// закрыть или всплывающее с захватом убрали щелчком мимо него. По
    /// умолчанию — закрыть её (и всплывающие от неё).
    fn closed(&mut self, shell: &mut Shell, surface: SurfaceId) {
        shell.close(surface);
    }

    /// Таймер из [`Shell::after`] сработал.
    fn timer(&mut self, _shell: &mut Shell, _token: u64) {}

    /// Сообщение из потока программы, через [`Shell::sender`].
    fn message(&mut self, _shell: &mut Shell, _message: Box<dyn Any + Send>) {}

    /// Файл, за которым просили следить ([`Shell::watch`]), поменялся.
    fn watched(&mut self, _shell: &mut Shell, _token: u64) {}

    /// Сеанс заперт ([`Shell::lock_session`]): композитор спрятал окна.
    fn locked(&mut self, _shell: &mut Shell) {}

    /// Композитор отказал запереть сеанс (заперт другим блокировщиком) или
    /// снял блокировку сам. Поверхностей блокировки больше нет.
    fn lock_finished(&mut self, shell: &mut Shell) {
        shell.exit();
    }

    /// Мышь пришла на поверхность (с другого монитора, после запуска).
    fn pointer_entered(&mut self, _shell: &mut Shell, _surface: SurfaceId) {}

    /// Сменилась раскладка или Caps Lock: [`Shell::keyboard_layout`],
    /// [`Shell::caps_lock`].
    fn keyboard_changed(&mut self, _shell: &mut Shell) {}
}

/// Кнопка мыши — для [`Program::click`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Right,
    Middle,
}

/// Отправить программе сообщение из другого потока.
pub type Sender = channel::Sender<Box<dyn Any + Send>>;

/// На чём рисуем: панель, окно, всплывающее или экран блокировки.
enum Surface {
    Layer(LayerSurface),
    Window(Window),
    Popup(Popup),
    Lock(SessionLockSurface),
}

impl Surface {
    fn wl_surface(&self) -> &wl_surface::WlSurface {
        match self {
            Surface::Layer(layer) => layer.wl_surface(),
            Surface::Window(window) => window.wl_surface(),
            Surface::Popup(popup) => popup.wl_surface(),
            Surface::Lock(lock) => lock.wl_surface(),
        }
    }

    fn commit(&self) {
        self.wl_surface().commit();
    }
}

/// Неподвижное куска, нарисованное один раз: [`Shell::draw_moving`].
struct Still {
    /// Пиксели буфера: слева, сверху, ширина, высота.
    region: (i32, i32, i32, i32),
    /// RGBA.
    pixels: Vec<u8>,
    /// Буферы кадров: вне мест движущегося в них одно и то же.
    buffers: Vec<Buffer>,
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
    /// На это мгновение заведён таймер кадра, который поверхность
    /// попросила на потом ([`Ui::wake_at`]).
    wake: Option<Duration>,
    /// Ждём от композитора знака, что прошлый кадр показан, — с этого
    /// мгновения.
    frame_pending: bool,
    pending_since: Duration,
    /// Последний отданный кадр нарисован посреди появления или ухода.
    unsettled: bool,
    /// Перерисовать только этот кусок (логические точки), если остальное
    /// цело (`dirty` нет): [`Shell::redraw_region`].
    region: Option<Rect>,
    /// Прошлый кадр — основа для перерисовки куска. Держится, только пока
    /// программа просит куски (`region_painter` есть).
    last: Vec<u8>,
    region_painter: Option<Painter>,
    scratch: Vec<u8>,
    /// Неподвижное куска, если движущееся рисуется отдельно.
    still: Option<Still>,
    /// Диктору — новое дерево, когда дойдут руки.
    access_stale: bool,
    access: access::Access,
    /// Отступы слоя от краёв; у окон их нет.
    margin: Option<Margin>,
    /// От какой поверхности всплыла.
    parent: Option<SurfaceId>,
    /// Поля под тень по краям: содержимое начинается в стольких точках от
    /// края. У всплывающих; у остальных — 0.
    shadow: i32,
    /// Всплывающее с захватом ввода.
    grab: bool,
    /// Гаснет перед закрытием ([`Shell::dismiss`]): ввода ей больше нет.
    closing: bool,
    /// Как слой берёт клавиатуру по своему описанию; у остальных — нет.
    keyboard: Option<KeyboardMode>,
    /// Слою отдана вся клавиатура на время меню от него
    /// ([`Shell::grab_keyboard_for`]).
    keyboard_lent: bool,
    /// Где композитор поставил всплывающее — от рамки родителя.
    placed: Option<(i32, i32)>,
    /// Как просили поставить всплывающее: новый размер — с тем же якорем.
    popup: Option<PopupSpec>,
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
    /// Место (мышь и клавиатура), у которого всплывающие берут захват.
    seat: Option<wl_seat::WlSeat>,
    /// Номер последнего нажатия кнопки мыши или клавиши: с ним композитор
    /// даст всплывающему захват.
    input_serial: u32,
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
    access_tx: access::Requests,
    messages: Sender,
    program: Option<Box<dyn Program>>,
    exit: bool,
    /// Монитор, который сейчас уходит: sctk зовёт `output_destroyed`, пока
    /// он ещё в списке, а программам его уже не видать — иначе они откроют
    /// на нём поверхность заново, и композитор отдаст её другому монитору.
    departing: Option<wl_output::WlOutput>,
    /// Когда проснётся страховка кадров ([`Shell::watch_frames`]).
    frame_watch: Option<Duration>,
    /// Блокировка сеанса (ext-session-lock): протокол и наша просьба.
    session_locks: SessionLockState,
    session_lock: Option<SessionLock>,
    /// Имена раскладок из описания клавиатуры и какая сейчас.
    layouts: Vec<String>,
    layout: u32,
}

/// Сколько ждать от композитора знака, что кадр показан, если кадр
/// нарисован посреди появления: не пришёл — рисовать дальше без него.
const FRAME_STALL: Duration = Duration::from_millis(250);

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

    let access_tx = access::listen(&event_loop.handle())?;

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
        seat: None,
        input_serial: 0,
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
        departing: None,
        frame_watch: None,
        session_locks: SessionLockState::new(&globals, &qh),
        session_lock: None,
        layouts: Vec::new(),
        layout: 0,
    };

    shell.with_program(|program, shell| program.start(shell));
    while !shell.exit {
        event_loop.dispatch(None, &mut shell)?;
        shell.flush();
    }
    // Последние просьбы (отпереть сеанс) — композитору до выхода.
    if let Err(e) = conn.flush() {
        warn!("Wayland: {e}");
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
        self.live_outputs()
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

    /// Мониторы, кроме уходящего ([`Shell::departing`]).
    fn live_outputs(&self) -> impl Iterator<Item = wl_output::WlOutput> + '_ {
        self.outputs
            .outputs()
            .filter(|o| self.departing.as_ref() != Some(o))
    }

    /// Монитор по имени, если он есть и не уходит.
    fn output_named(&self, name: &str) -> Option<wl_output::WlOutput> {
        self.live_outputs().find(|o| {
            (self.outputs.info(o))
                .and_then(|i| i.name)
                .is_some_and(|n| n == name)
        })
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

    /// Попросить композитор запереть сеанс: он спрячет окна и ответит
    /// [`Program::locked`] или, если не дал, [`Program::lock_finished`].
    /// Поверхности блокировки можно открывать сразу ([`Spec::Lock`]).
    pub fn lock_session(&mut self) -> Result<()> {
        if self.session_lock.is_some() {
            return Ok(());
        }
        let lock = (self.session_locks.lock(&self.qh))
            .context("композитор не умеет блокировку сеанса (ext-session-lock)")?;
        self.session_lock = Some(lock);
        Ok(())
    }

    /// Сеанс заперт нами: композитор подтвердил.
    pub fn session_locked(&self) -> bool {
        self.session_lock
            .as_ref()
            .is_some_and(SessionLock::is_locked)
    }

    /// Отпереть сеанс (пароль проверен) и закрыть поверхности блокировки.
    pub fn unlock_session(&mut self) {
        let Some(lock) = self.session_lock.take() else {
            return;
        };
        lock.unlock();
        let views: Vec<SurfaceId> = (self.views.iter())
            .filter(|v| matches!(v.surface, Surface::Lock(_)))
            .map(|v| v.id)
            .collect();
        for id in views {
            self.close(id);
        }
    }

    /// Включён ли Caps Lock.
    pub fn caps_lock(&self) -> bool {
        self.mods.caps_lock
    }

    /// Имя нынешней раскладки, как в описании клавиатуры («English (US)»).
    /// `None` — клавиатуры нет или раскладка одна без имени.
    pub fn keyboard_layout(&self) -> Option<&str> {
        (self.layouts.get(self.layout as usize))
            .map(String::as_str)
            .filter(|name| !name.is_empty())
    }

    /// Сколько раскладок: одна — показывать её незачем.
    pub fn keyboard_layouts(&self) -> usize {
        self.layouts.len()
    }

    /// Над какой поверхностью мышь.
    pub fn pointer_surface(&self) -> Option<SurfaceId> {
        self.pointer_on
    }

    /// У какой поверхности клавиатура.
    pub fn keyboard_surface(&self) -> Option<SurfaceId> {
        self.keyboard_on
    }

    /// Открыть поверхность с виджетами `ui`.
    pub fn open(&mut self, spec: Spec, ui: Ui) -> Result<SurfaceId> {
        if let Spec::Popup(popup) = &spec
            && !self
                .views
                .iter()
                .any(|v| v.id == popup.parent && !v.closing)
        {
            anyhow::bail!("всплывающее: родителя {:?} уже нет", popup.parent);
        }
        if let Spec::Popup(popup) = &spec
            && popup.grab
        {
            self.drop_fading_grabs();
        }
        let id = SurfaceId(self.next_id);
        self.next_id += 1;
        let wl_surface = self.compositor.create_surface(&self.qh);
        let mut popup_of = None;
        let mut scale = 1;
        let mut keyboard = None;
        let (surface, width, height, margin) = match spec {
            Spec::Layer(spec) => {
                let shell = (self.layer_shell.as_ref())
                    .context("композитор не умеет панели (layer-shell)")?;
                let output = spec.output.as_ref().and_then(|name| {
                    let found = self.output_named(name);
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
                layer.set_keyboard_interactivity(spec.keyboard.interactivity());
                layer.commit();
                let margin = Margin::at(spec.margin);
                keyboard = Some(spec.keyboard);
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
            Spec::Popup(spec) => {
                let popup = match self.create_popup(wl_surface.clone(), &spec) {
                    Ok(popup) => popup,
                    Err(e) => {
                        wl_surface.destroy();
                        return Err(e);
                    }
                };
                if spec.grab {
                    self.grab_keyboard_for(spec.parent);
                }
                // Масштаб — как у родителя, пока композитор не скажет свой:
                // первый кадр сразу чёткий.
                scale = self
                    .views
                    .iter()
                    .find(|v| v.id == spec.parent)
                    .map_or(1, |v| v.scale);
                popup.wl_surface().set_buffer_scale(scale);
                popup.wl_surface().commit();
                popup_of = Some(spec);
                (Surface::Popup(popup), 0, 0, None)
            }
            Spec::Lock(spec) => {
                let Some(lock) = &self.session_lock else {
                    wl_surface.destroy();
                    anyhow::bail!("поверхность блокировки: сеанс не запирали");
                };
                let Some(output) = self.output_named(&spec.output) else {
                    wl_surface.destroy();
                    anyhow::bail!("поверхность блокировки: монитора {} нет", spec.output);
                };
                let surface = lock.create_lock_surface(wl_surface, &output, &self.qh);
                (Surface::Lock(surface), 0, 0, None)
            }
        };
        let (width, height, parent, shadow, grab) = match &popup_of {
            Some(p) => (p.width, p.height, Some(p.parent), p.shadow as i32, p.grab),
            None => (width, height, None, 0, false),
        };
        let access = access::Access::new(&self.access_tx, id);
        self.views.push(View {
            id,
            surface,
            ui,
            painter: Painter::new(),
            configured: false,
            width,
            height,
            scale,
            dirty: true,
            wake: None,
            frame_pending: false,
            pending_since: Duration::ZERO,
            unsettled: false,
            region: None,
            last: Vec::new(),
            region_painter: None,
            still: None,
            scratch: Vec::new(),
            access_stale: true,
            access,
            margin,
            parent,
            shadow,
            grab,
            closing: false,
            keyboard,
            keyboard_lent: false,
            placed: None,
            popup: popup_of,
        });
        Ok(id)
    }

    /// Меню с захватом от `parent`: слою внизу цепочки, если он не берёт
    /// клавиатуру сам, — вся клавиатура, пока меню открыто. По протоколу
    /// её и так получает меню, но wlroots (sway) оставляет её там, где
    /// была, а слою без клавиатуры не даёт вовсе.
    fn grab_keyboard_for(&mut self, parent: SurfaceId) {
        let mut root = parent;
        while let Some(up) = self
            .views
            .iter()
            .find(|v| v.id == root)
            .and_then(|v| v.parent)
        {
            root = up;
        }
        let Some(view) = self.view_mut(root) else {
            return;
        };
        if let Surface::Layer(layer) = &view.surface
            && view.keyboard != Some(KeyboardMode::Exclusive)
            && !view.keyboard_lent
        {
            view.keyboard_lent = true;
            layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
            layer.commit();
        }
    }

    /// Гаснущие меню с захватом ещё живы, и для композитора верхние — они.
    /// Новое меню с захватом от панели было бы «не от верхнего»: ошибка
    /// протокола, клиента отключают (Smithay). Поэтому гаснущие — сразу.
    fn drop_fading_grabs(&mut self) {
        let views = self.views.iter().map(|v| (v.id, v.grab, v.closing));
        for id in fading_grabs(views) {
            self.close(id);
        }
    }

    /// Меню от слоя закрылись — клавиатура слоя как была. Пока меню гаснет,
    /// она ещё одолжена: вернуть её раньше — композитор (Alchemist) решит,
    /// что фокус ушёл, и снимет меню, не дав погаснуть.
    fn return_keyboard(&mut self) {
        let lent: Vec<SurfaceId> = (self.views.iter())
            .filter(|v| v.keyboard_lent)
            .map(|v| v.id)
            .collect();
        for id in lent {
            let busy = (self.views.iter()).any(|v| v.grab && v.id != id && self.within(v.id, id));
            if busy {
                continue;
            }
            let Some(view) = self.view_mut(id) else {
                continue;
            };
            view.keyboard_lent = false;
            if let (Surface::Layer(layer), Some(mode)) = (&view.surface, view.keyboard) {
                layer.set_keyboard_interactivity(mode.interactivity());
                layer.commit();
            }
        }
    }

    /// Где поставить всплывающее — для композитора (xdg_positioner).
    fn positioner(&self, spec: &PopupSpec) -> Result<XdgPositioner> {
        let xdg =
            (self.xdg_shell.as_ref()).context("композитор не умеет всплывающие (xdg-shell)")?;
        let parent = (self.views.iter().find(|v| v.id == spec.parent))
            .context("всплывающее: родителя уже нет")?;
        let place = Placement::new(spec, parent.shadow);
        let positioner = XdgPositioner::new(xdg).context("всплывающее: xdg_positioner")?;
        positioner.set_size(place.size.0, place.size.1);
        let (x, y, w, h) = place.rect;
        positioner.set_anchor_rect(x, y, w, h);
        positioner.set_anchor(place.anchor);
        positioner.set_gravity(place.gravity);
        positioner.set_constraint_adjustment(place.adjust);
        positioner.set_offset(place.offset.0, place.offset.1);
        Ok(positioner)
    }

    /// Тень — не часть меню: к якорю прикладывается содержимое, щелчки по
    /// полям уходят мимо. Размеры — поверхности, с полями `shadow`.
    fn fit_popup(&self, popup: &Popup, shadow: i32, width: u32, height: u32) {
        let s = shadow;
        let (w, h) = (
            (width as i32 - 2 * s).max(1),
            (height as i32 - 2 * s).max(1),
        );
        popup.xdg_surface().set_window_geometry(s, s, w, h);
        if s > 0
            && let Ok(region) = Region::new(&self.compositor)
        {
            region.add(s, s, w, h);
            popup
                .wl_surface()
                .set_input_region(Some(region.wl_region()));
        }
    }

    /// Всплывающее от родителя `spec.parent`: место — xdg_positioner,
    /// родитель — слой (get_popup слоя), окно или другое всплывающее. Ещё
    /// не показано: первый коммит — у вызывающего.
    fn create_popup(&self, wl_surface: wl_surface::WlSurface, spec: &PopupSpec) -> Result<Popup> {
        let xdg =
            (self.xdg_shell.as_ref()).context("композитор не умеет всплывающие (xdg-shell)")?;
        let parent = (self.views.iter().find(|v| v.id == spec.parent))
            .context("всплывающее: родителя уже нет")?;
        let positioner = self.positioner(spec)?;
        if matches!(parent.surface, Surface::Lock(_)) {
            anyhow::bail!("всплывающее от экрана блокировки не бывает");
        }
        let parent_xdg = match &parent.surface {
            Surface::Layer(_) | Surface::Lock(_) => None,
            Surface::Window(window) => Some(window.xdg_surface()),
            Surface::Popup(popup) => Some(popup.xdg_surface()),
        };
        let popup = Popup::from_surface(parent_xdg, &positioner, &self.qh, wl_surface, xdg)
            .context("всплывающее")?;
        if let Surface::Layer(layer) = &parent.surface {
            layer.get_popup(popup.xdg_popup());
        }
        self.fit_popup(&popup, spec.shadow as i32, spec.width, spec.height);
        if spec.grab {
            match &self.seat {
                Some(seat) => popup.xdg_popup().grab(seat, self.input_serial),
                None => warn!("всплывающее: мыши и клавиатуры нет — без захвата"),
            }
        }
        Ok(popup)
    }

    /// Закрыть поверхность и всплывающие от неё. Уже закрытую — ничего.
    pub fn close(&mut self, id: SurfaceId) {
        // Сначала всплывающие от неё, верхние раньше: композитор убирает
        // их только сверху вниз.
        let children: Vec<SurfaceId> = (self.views.iter())
            .filter(|v| v.parent == Some(id))
            .map(|v| v.id)
            .collect();
        for child in children.into_iter().rev() {
            self.close(child);
        }
        self.views.retain(|v| v.id != id);
        self.return_keyboard();
        if self.pointer_on == Some(id) {
            self.pointer_on = None;
        }
        if self.keyboard_on == Some(id) {
            self.keyboard_on = None;
        }
    }

    /// Убрать поверхность анимацией: она гаснет (`Ui::reveal` к нулю, на
    /// `rise` точек ниже) и закрывается, когда погасла; ввода ей больше
    /// нет. Всплывающие от неё гаснут вместе с ней. Выключенная анимация
    /// или поверхность, которую ещё не показали, — закрыть сразу.
    pub fn dismiss(&mut self, id: SurfaceId, rise: f64, motion: &Motion) {
        let now = self.now();
        let length = motion.length();
        let Some(view) = self.view_mut(id) else {
            return;
        };
        if length.is_zero() || !view.ui.was_committed() {
            return self.close(id);
        }
        if view.closing {
            return;
        }
        view.closing = true;
        view.ui.reveal(0.0, rise, motion, now);
        view.dirty = true;
        let children: Vec<SurfaceId> = (self.views.iter())
            .filter(|v| v.parent == Some(id))
            .map(|v| v.id)
            .collect();
        for child in children {
            self.dismiss(child, rise, motion);
        }
        if self.pointer_on == Some(id) {
            self.pointer_on = None;
        }
        // Закрыть, когда анимация кончится; кадр на запас.
        let inserted = self.loop_handle.insert_source(
            Timer::from_duration(length + Duration::from_millis(16)),
            move |_, _, shell| {
                if shell.views.iter().any(|v| v.id == id && v.closing) {
                    shell.close(id);
                }
                TimeoutAction::Drop
            },
        );
        if let Err(e) = inserted {
            warn!("таймер: {e}");
            self.close(id);
        }
    }

    /// Открыта ли ещё поверхность (и не гаснет перед закрытием).
    pub fn is_open(&self, id: SurfaceId) -> bool {
        self.views.iter().any(|v| v.id == id && !v.closing)
    }

    /// Верхнее всплывающее с захватом: ему — клавиатура, что бы ни
    /// говорил композитор.
    fn grab_top(&self) -> Option<SurfaceId> {
        (self.views.iter().rev())
            .find(|v| v.grab && !v.closing)
            .map(|v| v.id)
    }

    /// `id` — это `root` или всплыло от него (через сколько угодно
    /// родителей).
    fn within(&self, mut id: SurfaceId, root: SurfaceId) -> bool {
        loop {
            if id == root {
                return true;
            }
            match self
                .views
                .iter()
                .find(|v| v.id == id)
                .and_then(|v| v.parent)
            {
                Some(parent) => id = parent,
                None => return false,
            }
        }
    }

    /// Нажали на свою же поверхность `at` мимо всплывающих с захватом:
    /// композитор отдаёт такое нажатие нам, а не закрывает их сам. Закрыть
    /// их, как закрыл бы он: программе — [`Program::closed`] для начала
    /// каждой цепочки. `true` — было что закрывать, нажатие съедено.
    fn press_outside_grabs(&mut self, at: SurfaceId) -> bool {
        let roots: Vec<SurfaceId> = (self.views.iter())
            .filter(|v| v.grab && !v.closing)
            .filter(|v| {
                let parent = v.parent.and_then(|p| self.views.iter().find(|w| w.id == p));
                !parent.is_some_and(|p| p.grab)
            })
            .map(|v| v.id)
            .filter(|&root| !self.within(at, root))
            .collect();
        for &root in &roots {
            debug!(?root, "нажали мимо всплывающего — закрыть");
            self.with_program(|program, shell| program.closed(shell, root));
        }
        !roots.is_empty()
    }

    /// Виджеты поверхности, чтобы поменять: она перерисуется.
    pub fn ui(&mut self, id: SurfaceId) -> Option<&mut Ui> {
        let view = self.views.iter_mut().find(|v| v.id == id)?;
        view.dirty = true;
        view.access_stale = true;
        Some(&mut view.ui)
    }

    /// Нарисовать поверхность заново, ничего в ней не меняя: подвинулась
    /// подложка. Диктору новое дерево не нужно.
    pub fn redraw(&mut self, id: SurfaceId) {
        if let Some(view) = self.views.iter_mut().find(|v| v.id == id) {
            view.dirty = true;
        }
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
    pub fn redraw_region(&mut self, id: SurfaceId, rect: Rect) {
        let Some(view) = self.view_mut(id) else {
            return;
        };
        view.region_painter.get_or_insert_with(Painter::new);
        view.region = Some(view.region.map_or(rect, |r| r.union(rect)));
    }

    /// Новый размер поверхности слоя или всплывающего, в логических точках.
    /// Всплывающее композитор ставит у его якоря заново
    /// (`xdg_popup.reposition`); не умеет — оно остаётся, каким было.
    pub fn resize(&mut self, id: SurfaceId, width: u32, height: u32) {
        let Some(index) = self.views.iter().position(|v| v.id == id) else {
            return;
        };
        let view = &self.views[index];
        if (view.width, view.height) == (width, height) {
            return;
        }
        match (&view.surface, &view.popup) {
            (Surface::Layer(layer), _) => {
                layer.set_size(width, height);
                layer.commit();
            }
            // Пока композитор не поставил его в первый раз — рано.
            (Surface::Popup(popup), Some(spec)) if view.configured => {
                let spec = PopupSpec {
                    width,
                    height,
                    ..spec.clone()
                };
                match self.positioner(&spec) {
                    Ok(positioner) => popup.reposition(&positioner, 0),
                    Err(e) => warn!("{e:#}"),
                }
                self.views[index].popup = Some(spec);
            }
            _ => {}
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

    /// Где композитор поставил всплывающее `id`: сдвиг от рамки родителя
    /// (без полей под тень). Отрицательный `x` — перенёс налево.
    pub fn placed(&self, id: SurfaceId) -> Option<(i32, i32)> {
        self.views.iter().find(|v| v.id == id)?.placed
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
                view.access.update(|| ui.access_tree(now));
            }
            if view.wants_frame() && !view.frame_pending {
                self.draw(i);
            }
        }
        self.plan_wakes(now);
        self.watch_frames(now);
    }

    /// Поверхность попросила кадр на потом ([`Ui::wake_at`]): полоса
    /// прокрутки отстояла своё и начинает таять. До того мгновения кадров
    /// нет — только таймер.
    fn plan_wakes(&mut self, now: Duration) {
        for view in &mut self.views {
            if view.wants_frame() {
                continue;
            }
            let Some(at) = view.ui.wake_at() else {
                continue;
            };
            if view.wake.is_some_and(|planned| planned <= at) {
                continue;
            }
            view.wake = Some(at);
            let id = view.id;
            let timer = Timer::from_duration(at.saturating_sub(now));
            let inserted = self.loop_handle.insert_source(timer, move |_, _, shell| {
                let now = shell.now();
                if let Some(view) = shell.views.iter_mut().find(|v| v.id == id) {
                    view.wake = None;
                    // Рано (полосу снова тронули) — flush заведёт новый.
                    view.dirty |= view.ui.wake_at().is_some_and(|at| at <= now);
                }
                TimeoutAction::Drop
            });
            if let Err(e) = inserted {
                warn!("таймер: {e}");
                view.wake = None;
            }
        }
    }

    /// Страховка, чтобы поверхность не застыла полупрозрачной до следующего
    /// события (мыши, клавиши): если кадр нарисован посреди появления или
    /// ухода, а композитор дольше [`FRAME_STALL`] молчит, что показал его,
    /// цикл сам проснётся и дорисует. Прочие анимации ждут композитор
    /// сколько надо: на погашенном мониторе он кадров не просит, и рисовать
    /// там незачем. В покое таймера нет.
    fn watch_frames(&mut self, now: Duration) {
        let stalled = |v: &View| v.frame_pending && v.unsettled && v.wants_frame();
        let Some(at) = (self.views.iter())
            .filter(|v| stalled(v))
            .map(|v| v.pending_since + FRAME_STALL)
            .min()
        else {
            return;
        };
        if self.frame_watch.is_some_and(|planned| planned <= at) {
            return;
        }
        self.frame_watch = Some(at);
        let timer = Timer::from_duration(at.saturating_sub(now));
        let inserted = self.loop_handle.insert_source(timer, move |_, _, shell| {
            shell.frame_watch = None;
            let now = shell.now();
            for view in &mut shell.views {
                if stalled(view) && now.saturating_sub(view.pending_since) >= FRAME_STALL {
                    debug!(id = ?view.id, "композитор молчит о кадре: рисуем дальше");
                    view.frame_pending = false;
                }
            }
            // Нарисует flush после этого витка; ещё молчит — новый таймер.
            TimeoutAction::Drop
        });
        if let Err(e) = inserted {
            warn!("таймер: {e}");
            self.frame_watch = None;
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
            view.pending_since = now;
            return;
        }
        if !view.dirty {
            return self.draw_region(index);
        }
        view.region = None;
        view.still = None;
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
        // Поверхность ловит мышь только плашками: их места — вместе с кадром.
        if let Some(plates) = view.ui.take_input_region()
            && let Ok(region) = Region::new(&self.compositor)
        {
            for r in plates {
                let (x, y) = (r.x0.round() as i32, r.y0.round() as i32);
                region.add(x, y, r.width().round() as i32, r.height().round() as i32);
            }
            surface.set_input_region(Some(region.wl_region()));
        }
        // Непрозрачные плашки — композитору: из них он рисует «ртуть».
        if let Some(plates) = view.ui.take_plates(now)
            && let Ok(region) = Region::new(&self.compositor)
        {
            // Углы скруглены: плашка — крестом из двух прямоугольников.
            let round = view.ui.theme.shape.radius.ceil() as i32;
            for r in plates {
                let (x, y) = (r.x0.round() as i32, r.y0.round() as i32);
                let (w, h) = (r.width().round() as i32, r.height().round() as i32);
                let round = round.min(w / 2 - 1).min(h / 2 - 1).max(0);
                region.add(x + round, y, w - 2 * round, h);
                region.add(x, y + round, w, h - 2 * round);
            }
            surface.set_opaque_region(Some(region.wl_region()));
        }
        surface.damage_buffer(0, 0, w, h);
        surface.frame(&self.qh, FrameCallbackData(surface.clone()));
        if let Err(e) = buffer.attach_to(surface) {
            warn!("буфер не прикрепить: {e}");
        }
        view.surface.commit();
        view.frame_pending = true;
        view.pending_since = now;
        view.unsettled = view.ui.revealing(now);
        view.ui.committed(self.start.elapsed());
        view.dirty = view.ui.animating(now);
        // Ширины доехали — у виджетов новые места: диктору новое дерево.
        view.access_stale |= view.ui.take_moved();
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
        let moving = view.ui.moving();
        if !moving.is_empty() && !view.ui.revealing(now) {
            return self.draw_moving(index, (x0, y0, rw, rh), &moving);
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
        view.pending_since = now;
        view.unsettled = view.ui.revealing(now);
        view.ui.committed(self.start.elapsed());
        view.dirty = view.ui.animating(now);
        // Ширины доехали — у виджетов новые места: диктору новое дерево.
        view.access_stale |= view.ui.take_moved();
    }

    /// Кусок `region` (пиксели: слева, сверху, ширина, высота), в котором
    /// движется только то, что в `moving`: неподвижное рисуется один раз, а
    /// композитору достаются лишь эти места.
    fn draw_moving(&mut self, index: usize, region: (i32, i32, i32, i32), moving: &[Rect]) {
        let now = self.now();
        let view = &mut self.views[index];
        let (x0, y0, rw, rh) = region;
        let sf = f64::from(view.scale);
        let (w, h) = (
            view.width as i32 * view.scale,
            view.height as i32 * view.scale,
        );
        let painter = view.region_painter.get_or_insert_with(Painter::new);
        let begin = |painter: &mut Painter| {
            painter.begin_region(rw as u16, rh as u16, sf, (f64::from(x0), f64::from(y0)));
        };
        if view.still.as_ref().is_none_or(|s| s.region != region) {
            let mut pixels = vec![0; (rw * rh * 4) as usize];
            begin(painter);
            painter.only(Pass::Still);
            view.ui.paint(painter, now);
            painter.finish(&mut pixels);
            view.scratch.clear();
            view.scratch.extend_from_slice(&pixels);
            view.still = Some(Still {
                region,
                pixels,
                buffers: Vec::new(),
            });
        }
        let Some(still) = &mut view.still else { return };
        // Места — пикселями куска.
        let places: Vec<[usize; 4]> = (moving.iter())
            .map(|r| {
                let x = |v: f64| (v - f64::from(x0)).clamp(0.0, f64::from(rw)) as usize;
                let y = |v: f64| (v - f64::from(y0)).clamp(0.0, f64::from(rh)) as usize;
                [
                    x((r.x0 * sf).floor()),
                    y((r.y0 * sf).floor()),
                    x((r.x1 * sf).ceil()),
                    y((r.y1 * sf).ceil()),
                ]
            })
            .filter(|[x0, y0, x1, y1]| x0 < x1 && y0 < y1)
            .collect();
        let row = rw as usize * 4;
        for [x0, y0, x1, y1] in &places {
            for y in *y0..*y1 {
                let line = y * row + x0 * 4..y * row + x1 * 4;
                view.scratch[line.clone()].copy_from_slice(&still.pixels[line]);
            }
        }
        begin(painter);
        view.ui.paint_moving(painter, now);
        painter.finish_over(&mut view.scratch);

        // Буфер, который композитор уже вернул, отличается только этими
        // местами: остальное в него не копировать.
        let free = (still.buffers.iter()).position(|b| b.canvas(&mut self.pool).is_some());
        let buffer = match free {
            Some(at) => still.buffers.remove(at),
            None => match self.pool.create_buffer(w, h, w * 4, self.format) {
                Ok((buffer, canvas)) => {
                    canvas.copy_from_slice(&view.last);
                    buffer
                }
                Err(e) => {
                    warn!("буфер {w}×{h}: {e}");
                    return;
                }
            },
        };
        let Some(canvas) = buffer.canvas(&mut self.pool) else {
            return;
        };
        let swap = self.format == wl_shm::Format::Argb8888;
        let surface = view.surface.wl_surface();
        for [px0, py0, px1, py1] in &places {
            for y in *py0..*py1 {
                let from = &view.scratch[y * row + px0 * 4..y * row + px1 * 4];
                let at = ((y0 as usize + y) * w as usize + x0 as usize + px0) * 4;
                let to = &mut canvas[at..at + from.len()];
                to.copy_from_slice(from);
                if swap {
                    for px in to.chunks_exact_mut(4) {
                        px.swap(0, 2);
                    }
                }
            }
            surface.damage_buffer(
                x0 + *px0 as i32,
                y0 + *py0 as i32,
                (px1 - px0) as i32,
                (py1 - py0) as i32,
            );
        }
        surface.frame(&self.qh, FrameCallbackData(surface.clone()));
        if let Err(e) = buffer.attach_to(surface) {
            warn!("буфер не прикрепить: {e}");
        }
        view.surface.commit();
        still.buffers.push(buffer);
        // Больше трёх не нужно: показанный, следующий и запасной.
        if still.buffers.len() > 3 {
            still.buffers.remove(0);
        }
        view.frame_pending = true;
        view.pending_since = now;
        view.unsettled = false;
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

    /// Клавиша нажата или повторяется, пока её держат. Открыто всплывающее
    /// с захватом — ей ему, даже если композитор оставил клавиатуру у
    /// родителя.
    fn on_key(&mut self, event: KeyEvent) {
        let Some(id) = self.keyboard_on.map(|on| self.grab_top().unwrap_or(on)) else {
            return;
        };
        if self.views.iter().any(|v| v.id == id && v.closing) {
            return;
        }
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
    fn output_destroyed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.departing = Some(output);
        self.with_program(|program, shell| program.outputs_changed(shell));
        self.departing = None;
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

impl SessionLockHandler for Shell {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        debug!("сеанс заперт");
        self.with_program(|program, shell| program.locked(shell));
    }

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        debug!("композитор снял или не дал блокировку");
        // Просьба отработана: держать её дальше нельзя (unlock на ней —
        // ошибка протокола), поверхности блокировки больше не нужны.
        if let Some(lock) = self.session_lock.take() {
            drop(lock);
        }
        let views: Vec<SurfaceId> = (self.views.iter())
            .filter(|v| matches!(v.surface, Surface::Lock(_)))
            .map(|v| v.id)
            .collect();
        for id in views {
            self.close(id);
        }
        self.with_program(|program, shell| program.lock_finished(shell));
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: SessionLockSurface,
        configure: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        let Some(view) = self
            .views
            .iter_mut()
            .find(|v| v.surface.wl_surface() == surface.wl_surface())
        else {
            return;
        };
        let size = configure.new_size;
        let first = !view.configured;
        view.configured = true;
        if first || size != (view.width, view.height) {
            (view.width, view.height) = size;
            view.dirty = true;
            view.frame_pending = false;
        }
    }
}

impl PopupHandler for Shell {
    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        popup: &Popup,
        configure: PopupConfigure,
    ) {
        let Some(view) = self
            .views
            .iter_mut()
            .find(|v| v.surface.wl_surface() == popup.wl_surface())
        else {
            return;
        };
        // Композитор говорит размер содержимого — поля под тень сверху.
        let pad = 2 * view.shadow.max(0) as u32;
        let size = (
            u32::try_from(configure.width).map_or(view.width, |w| w + pad),
            u32::try_from(configure.height).map_or(view.height, |h| h + pad),
        );
        let first = !view.configured;
        view.configured = true;
        view.placed = Some(configure.position);
        let resized = size != (view.width, view.height);
        if first || resized {
            (view.width, view.height) = size;
            view.dirty = true;
            view.frame_pending = false;
        }
        if resized {
            let shadow = view.shadow;
            self.fit_popup(popup, shadow, size.0, size.1);
        }
    }

    fn done(&mut self, _: &Connection, _: &QueueHandle<Self>, popup: &Popup) {
        let Some(id) = self.view_of(popup.wl_surface()) else {
            return;
        };
        debug!(?id, "композитор убрал всплывающее");
        self.with_program(|program, shell| program.closed(shell, id));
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
        let was = (view.width, view.height);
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
        if was != (view.width, view.height) {
            let id = view.id;
            view.ui
                .resize(f64::from(view.width), f64::from(view.height));
            self.with_program(|program, shell| program.resized(shell, id));
        }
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
        self.seat.get_or_insert_with(|| seat.clone());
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
            // Отпустить — после разбора событий: sctk при этом снимает
            // таймер повтора клавиш, а calloop посреди разбора событий
            // Wayland снимать источники не даёт (паника RefCell). Так
            // бывает, когда уходит виртуальная клавиатура (wtype).
            self.loop_handle.insert_idle(move |_| keyboard.release());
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
            // Гаснущей перед закрытием ввода нет.
            if self.views.iter().any(|v| v.id == id && v.closing) {
                continue;
            }
            if let PointerEventKind::Press { serial, .. } = event.kind {
                self.input_serial = serial;
                if self.press_outside_grabs(id) {
                    continue;
                }
            }
            let at = Point::new(event.position.0, event.position.1);
            let input = match event.kind {
                PointerEventKind::Enter { serial } => {
                    if let Some(shape) = &self.cursor_shape {
                        shape.set_shape(serial, Shape::Default);
                    }
                    self.pointer_on = Some(id);
                    self.with_program(|program, shell| program.pointer_entered(shell, id));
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
                PointerEventKind::Axis {
                    vertical, source, ..
                } => {
                    // Колесо — щелчками (новые композиторы шлют их долями
                    // по 120), тачпад — точками пути.
                    let wheel = matches!(
                        source,
                        Some(wl_pointer::AxisSource::Wheel | wl_pointer::AxisSource::WheelTilt)
                    );
                    let scroll = if vertical.value120 != 0 {
                        Scroll::wheel(f64::from(vertical.value120) / 120.0)
                    } else if vertical.discrete != 0 {
                        Scroll::wheel(f64::from(vertical.discrete))
                    } else if wheel {
                        Scroll::wheel(vertical.absolute / 15.0)
                    } else {
                        Scroll::touch(vertical.absolute)
                    };
                    if scroll.steps == 0.0 {
                        continue;
                    }
                    Input::Scroll(scroll)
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
        self.input_serial = serial;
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
        layout: u32,
    ) {
        let changed = modifiers.caps_lock != self.mods.caps_lock || layout != self.layout;
        self.mods = modifiers;
        self.layout = layout;
        if changed {
            self.with_program(|program, shell| program.keyboard_changed(shell));
        }
    }

    fn update_keymap(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        keymap: Keymap<'_>,
    ) {
        let layouts = keys::group_names(&keymap.as_string());
        if layouts != self.layouts {
            self.layouts = layouts;
            self.with_program(|program, shell| program.keyboard_changed(shell));
        }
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
    fn new_menu_drops_only_fading_grabs_topmost_first() {
        let views = [
            (SurfaceId(1), false, false), // панель
            (SurfaceId(2), true, true),   // гаснущее меню
            (SurfaceId(3), true, true),   // его подменю
            (SurfaceId(4), true, false),  // живое меню на другой панели
            (SurfaceId(5), false, true),  // гаснущее без захвата
        ];
        assert_eq!(
            fading_grabs(views.into_iter()),
            vec![SurfaceId(3), SurfaceId(2)]
        );
    }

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

    fn popup(side: Side, anchor: Rect) -> PopupSpec {
        PopupSpec {
            parent: SurfaceId(0),
            anchor,
            side,
            width: 240,
            height: 140,
            offset: (0, 6),
            shadow: 20,
            grab: true,
        }
    }

    #[test]
    fn menu_under_top_bar_and_over_bottom_bar() {
        use xdg_positioner::{Anchor as A, ConstraintAdjustment as C, Gravity as G};
        // Ячейка панели вверху: меню под её серединой, места нет — вверх
        // или вдоль края, но не за монитор.
        let cell = Rect::new(1200.4, 3.0, 1260.0, 27.0);
        let p = Placement::new(&popup(Side::Below, cell), 0);
        assert_eq!(p.rect, (1200, 3, 60, 24));
        assert_eq!((p.anchor, p.gravity), (A::Bottom, G::Bottom));
        assert!(p.adjust.contains(C::SlideX | C::FlipY | C::SlideY));
        assert_eq!(p.offset, (0, 6));
        // Размер — без полей под тень.
        assert_eq!(p.size, (200, 100));
        // Панель внизу: над ячейкой.
        let spec = PopupSpec {
            offset: (0, -6),
            ..popup(Side::Above, cell)
        };
        let p = Placement::new(&spec, 0);
        assert_eq!((p.anchor, p.gravity), (A::Top, G::Top));
        assert_eq!(p.offset, (0, -6));
    }

    #[test]
    fn submenu_beside_item_counts_from_parent_content() {
        use xdg_positioner::{Anchor as A, ConstraintAdjustment as C, Gravity as G};
        // Пункт в меню с полями 20: якорь — от края карточки, не поверхности.
        let item = Rect::new(20.0, 65.0, 220.0, 95.0);
        let p = Placement::new(&popup(Side::Right, item), 20);
        assert_eq!(p.rect, (0, 45, 200, 30));
        assert_eq!((p.anchor, p.gravity), (A::TopRight, G::BottomRight));
        // У правого края — налево, у нижнего — вверх.
        assert!(p.adjust.contains(C::FlipX | C::SlideY));
        let p = Placement::new(&popup(Side::Left, item), 20);
        assert_eq!((p.anchor, p.gravity), (A::TopLeft, G::BottomLeft));
        // Пустой якорь — хотя бы точка: протокол не терпит нулевой.
        let p = Placement::new(&popup(Side::Right, Rect::new(5.0, 5.0, 5.0, 5.0)), 0);
        assert_eq!(p.rect, (5, 5, 1, 1));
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
