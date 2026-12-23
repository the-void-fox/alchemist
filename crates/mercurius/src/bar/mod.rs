//! Панель: по одной на монитор, три плашки — слева, посередине и справа, —
//! а за ними линия через весь экран (`line.rs`); или, как `style = "solid"`,
//! сплошная полоса. Состояние столов, окон, режима и раскладки приходит от
//! Alchemist по IPC, система (процессор, память, сеть, звук, заряд) — из
//! опроса в своём потоке, часы тикают по таймеру ровно на границе минуты.
//!
//! Модули — плагины: cargo-фича `bar-…` и место в `left`/`center`/`right`
//! в `bar.toml`; «|» там же — черта между группами (`rule.rs`). Щелчок по
//! звуку, сети, заряду и часам открывает их карточку (`cards`).

// Модули выключаются фичами: с неполным набором часть общего кода не
// нужна — это не ошибка.
#![cfg_attr(
    not(all(
        feature = "bar-workspaces",
        feature = "bar-title",
        feature = "bar-clock",
        feature = "bar-keyboard",
        feature = "bar-audio",
        feature = "bar-battery",
        feature = "bar-network",
        feature = "bar-vpn",
        feature = "bar-system",
        feature = "bar-tray",
        feature = "bar-media",
        feature = "bar-bluetooth",
        feature = "bar-cards",
        feature = "bar-power-profiles"
    )),
    allow(dead_code, unused_imports, unused_variables)
)]

#[cfg(feature = "bar-bluetooth")]
mod bluetooth;
#[cfg(feature = "bar-cards")]
mod cards;
mod cell;
mod line;
#[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
mod menu;
mod rule;
mod sys;
#[cfg(feature = "bar-tray")]
mod tray;
#[cfg(feature = "bar-tray")]
mod tray_view;
#[cfg(feature = "bar-wave")]
mod wave;
#[cfg(feature = "bar-workspaces")]
mod workspaces;

use std::{collections::HashMap, path::PathBuf, sync::mpsc::Sender as StdSender, time::Duration};

use anyhow::{Result, bail};
use mercurius::{
    config::Layers,
    layout::{Align, Group},
    shell::{
        Button, LayerSpec, PopupSpec, Program, Shell, Side, Spec, SurfaceId, run, short_layout,
    },
    theme::ThemeSource,
    ui::{Frame, Ui},
    widget::Response,
};
use serde::Deserialize;
use serde_json::json;
use tracing::{info, warn};
use vello_cpu::kurbo::{Point, Rect};

use self::{
    cell::{Cell, Ink, Look},
    line::Line,
    rule::Rule,
    sys::{Polled, Snapshot},
};
#[cfg(feature = "bar-media")]
use crate::media;
use crate::{
    alchemist::{self, Event},
    clock,
};

const BUILTIN: &str = include_str!("../../bar.toml");

const CONFIG: u64 = 1;
const DND: u64 = 2;
#[cfg(feature = "bar-wave")]
const WAVE: u64 = 3;
const CLOCK: u64 = 1 << 32;
/// Черта между группами — в списках модулей.
const RULE: &str = "|";
/// Рамка плашки: отступ внутри считается от неё.
const BORDER: f64 = 1.0;
/// Наведение на пункт меню выждало задержку: открыть подменю.
const MENU_HOVER: u64 = 1 << 40;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    style: Style,
    height: u32,
    position: Position,
    outputs: Vec<String>,
    interval: f64,
    /// Подписи модулей («СЕТЬ», «ЦП») — у всех разом.
    labels: bool,
    /// Между модулями: слева, посередине, справа.
    gap: [f64; 3],
    /// От края плашки (или полосы) до крайнего модуля.
    padding: f64,
    islands: IslandsConfig,
    line: LineConfig,
    left: Vec<String>,
    center: Vec<String>,
    right: Vec<String>,
    sigil: Sigil,
    workspaces: WorkspacesConfig,
    mode: Plain,
    title: Title,
    clock: ClockConfig,
    keyboard: KeyboardConfig,
    audio: AudioConfig,
    battery: BatteryConfig,
    network: NetworkConfig,
    vpn: VpnConfig,
    cpu: Plain,
    memory: Plain,
    dnd: DndConfig,
    tray: TrayConfig,
    media: MediaConfig,
    bluetooth: BluetoothConfig,
    cards: CardsConfig,
    menu: MenuConfig,
}

/// Вид панели.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Style {
    /// Три плашки, между ними — обои.
    Islands,
    /// Сплошная полоса от края до края.
    Solid,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct IslandsConfig {
    /// Высота плашки; стоит посередине высоты панели.
    height: u32,
    /// От плашки до бокового края экрана.
    margin: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct LineConfig {
    enabled: bool,
    /// Идёт волной, пока играет звук (фича `bar-wave`).
    #[cfg_attr(not(feature = "bar-wave"), allow(dead_code))]
    wave: bool,
    #[cfg_attr(not(feature = "bar-wave"), allow(dead_code))]
    wave_form: WaveForm,
    #[cfg_attr(not(feature = "bar-wave"), allow(dead_code))]
    wave_span: f64,
    #[cfg_attr(not(feature = "bar-wave"), allow(dead_code))]
    wave_height: f64,
    #[cfg_attr(not(feature = "bar-wave"), allow(dead_code))]
    wave_length: f64,
    #[cfg_attr(not(feature = "bar-wave"), allow(dead_code))]
    wave_speed: f64,
    #[cfg_attr(not(feature = "bar-wave"), allow(dead_code))]
    wave_fps: f64,
}

/// Какой волной идёт линия.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum WaveForm {
    /// Повторяет сам звук, как осциллограф.
    Sound,
    /// Своя плавная волна; от звука — только высота.
    Calm,
}

/// Карточки модулей — все разом; у модуля — ещё и свой ключ `card`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct CardsConfig {
    enabled: bool,
    /// Как часто открытая карточка перечитывает своё, секунды.
    interval: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct MenuConfig {
    /// Сколько держать курсор на пункте, чтобы открылось подменю, мс.
    submenu_delay: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct BluetoothConfig {
    /// Знак: алхимический символ.
    glyph: String,
    label: String,
    /// Дольше этого имя единственного устройства обрезается.
    max_name: usize,
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct TrayConfig {
    /// Размер значка, точки.
    size: f64,
    /// Серыми, в цвете — под курсором.
    gray: bool,
    /// Показывать и «спящие» значки (Status = Passive).
    passive: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct MediaConfig {
    label: String,
    /// Длиннее этого числа символов — обрезать с «…» (0 — не обрезать).
    max_width: usize,
    /// Знак, пока играет, и знак на паузе.
    glyph_playing: String,
    glyph_paused: String,
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct DndConfig {
    glyph: String,
    /// Что написать рядом, пока включено.
    text: String,
    /// Показывать бледный знак и выключенным: щёлкнуть — включить.
    show_off: bool,
    /// Число пропущенных уведомлений рядом со знаком (приглушённо).
    badge: bool,
    on_click: String,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Position {
    Top,
    Bottom,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Sigil {
    glyph: String,
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[allow(dead_code)]
struct WorkspacesConfig {
    #[cfg(feature = "bar-workspaces")]
    style: workspaces::Style,
    #[cfg(not(feature = "bar-workspaces"))]
    style: String,
    empty: bool,
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Plain {
    label: String,
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Title {
    app: bool,
    /// Длиннее этого числа символов — обрезать с «…» (0 — не обрезать).
    max_width: usize,
    label: String,
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct ClockConfig {
    seconds: bool,
    date: bool,
    planet: bool,
    card: bool,
    label: String,
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct KeyboardConfig {
    label: String,
    on_click: String,
    names: HashMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct AudioConfig {
    label: String,
    step: u32,
    max: u32,
    card: bool,
    /// Знаки выходов и входов на карточке.
    glyph_output: String,
    glyph_input: String,
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct BatteryConfig {
    label: String,
    warn: u32,
    card: bool,
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct NetworkConfig {
    label: String,
    speed: bool,
    card: bool,
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct VpnConfig {
    label: String,
    /// Знак перед именем туннеля.
    glyph: String,
    on_click: String,
}

impl Config {
    /// Плашка по высоте панели: верх и низ. У сплошной полосы — она вся.
    fn plate(&self) -> (f64, f64) {
        let panel = f64::from(self.height);
        let air = match self.style {
            Style::Islands => (panel - f64::from(self.islands.height)).max(0.0) / 2.0,
            Style::Solid => 0.0,
        };
        (air, panel - air)
    }

    /// Списки модулей: левый, средний, правый.
    fn sides(&self) -> [&[String]; 3] {
        [&self.left, &self.center, &self.right]
    }

    /// Подпись модуля, если они включены и она задана.
    fn label<'a>(&self, label: &'a str) -> Option<&'a str> {
        (self.labels && !label.is_empty()).then_some(label)
    }

    /// Имя черты: `n`-й модуль стороны `side`.
    fn rule_id(side: usize, n: usize) -> String {
        format!("|{side}.{n}")
    }

    fn uses(&self, module: &str) -> bool {
        [&self.left, &self.center, &self.right]
            .into_iter()
            .flatten()
            .any(|m| m == module)
    }

    /// Команда на щелчок, если её задали вместо обычного действия.
    fn on_click(&self, module: &str) -> &str {
        match module {
            "sigil" => &self.sigil.on_click,
            "workspaces" => &self.workspaces.on_click,
            "mode" => &self.mode.on_click,
            "title" => &self.title.on_click,
            "clock" => &self.clock.on_click,
            "keyboard" => &self.keyboard.on_click,
            "audio" => &self.audio.on_click,
            "battery" => &self.battery.on_click,
            "network" => &self.network.on_click,
            "vpn" => &self.vpn.on_click,
            "cpu" => &self.cpu.on_click,
            "memory" => &self.memory.on_click,
            "dnd" => &self.dnd.on_click,
            "media" => &self.media.on_click,
            "bluetooth" => &self.bluetooth.on_click,
            _ => "",
        }
    }

    /// Щелчок по модулю открывает его карточку: собрана, не выключена и не
    /// заменена своей командой.
    fn card(&self, module: &str) -> bool {
        let own = match module {
            "audio" => self.audio.card,
            "network" => self.network.card,
            "battery" => self.battery.card,
            "clock" => self.clock.card,
            _ => false,
        };
        cfg!(feature = "bar-cards")
            && built(module)
            && self.cards.enabled
            && own
            && self.on_click(module).is_empty()
    }
}

/// Модуль собран (его фича включена)?
// Со всеми фичами ветки сливаются в `true`, но наборы фич бывают разные.
#[allow(clippy::match_like_matches_macro)]
fn built(module: &str) -> bool {
    match module {
        "sigil" | "mode" | RULE => true,
        "workspaces" => cfg!(feature = "bar-workspaces"),
        "title" => cfg!(feature = "bar-title"),
        "clock" => cfg!(feature = "bar-clock"),
        "keyboard" => cfg!(feature = "bar-keyboard"),
        "audio" => cfg!(feature = "bar-audio"),
        "battery" => cfg!(feature = "bar-battery"),
        "network" => cfg!(feature = "bar-network"),
        "vpn" => cfg!(feature = "bar-vpn"),
        "cpu" | "memory" => cfg!(feature = "bar-system"),
        "dnd" => cfg!(feature = "bar-dnd"),
        "tray" => cfg!(feature = "bar-tray"),
        "media" => cfg!(feature = "bar-media"),
        "bluetooth" => cfg!(feature = "bar-bluetooth"),
        _ => false,
    }
}

/// Что известно от Alchemist.
#[derive(Default)]
struct World {
    connected: bool,
    monitors: Vec<alchemist::Monitor>,
    workspaces: Vec<alchemist::Workspace>,
    windows: Vec<alchemist::Window>,
    mode: Option<String>,
    keyboard: Option<alchemist::Keyboard>,
    /// Монитор → окно, которое на нём было в фокусе последним.
    last: HashMap<String, u64>,
}

impl World {
    fn apply(&mut self, event: Event) {
        self.connected = true;
        match event {
            Event::Monitors(m) => self.monitors = m,
            Event::Workspaces(w) => self.workspaces = w,
            Event::Windows(w) => self.windows = w,
            Event::Focus(Some(w)) => {
                if let Some(m) = &w.monitor {
                    self.last.insert(m.clone(), w.id);
                }
            }
            Event::Focus(None) => {
                if let Some(m) = self.monitors.iter().find(|m| m.focused) {
                    self.last.remove(&m.name);
                }
            }
            Event::Mode(m) => self.mode = m,
            Event::Keyboard(k) => self.keyboard = Some(k),
            Event::Lost => *self = Self::default(),
        }
    }

    /// Окно для заголовка на мониторе: последнее в фокусе, если оно ещё
    /// на показанном столе.
    fn title(&self, monitor: &str) -> Option<&alchemist::Window> {
        let id = self.last.get(monitor)?;
        let shown = self.monitors.iter().find(|m| m.name == monitor)?.workspace;
        self.windows
            .iter()
            .find(|w| w.id == *id)
            .filter(|w| w.monitor.as_deref() == Some(monitor) && w.workspace == Some(shown))
    }
}

struct Panel {
    output: String,
    id: SurfaceId,
}

struct Bar {
    config: Config,
    layers: Layers,
    panels: Vec<Panel>,
    world: World,
    sys: Snapshot,
    poke: Option<StdSender<()>>,
    long_date: bool,
    /// «Не беспокоить» у сервера уведомлений; `None` — сервера нет.
    dnd: Option<bool>,
    /// Сколько пропущенных уведомлений (вторая строка файла сервера).
    missed: u32,
    #[cfg(feature = "bar-tray")]
    tray: TrayState,
    #[cfg(feature = "bar-media")]
    media: MediaState,
    #[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
    menu: MenuState,
    #[cfg(feature = "bar-bluetooth")]
    bluetooth: BluetoothState,
    #[cfg(feature = "bar-cards")]
    cards: cards::Cards,
    #[cfg(feature = "bar-wave")]
    wave: wave::Wave,
    subscribed: bool,
    /// Номер очередного тика часов: перечитали настройки — старый тик
    /// не заводит второй.
    ticks: u64,
}

pub fn main(args: &[String], theme_path: Option<PathBuf>) -> Result<()> {
    if let Some(other) = args.first() {
        bail!("панель: непонятный аргумент «{other}»; см. mercurius --help");
    }
    let source = ThemeSource::new(theme_path);
    let theme = source.load()?;
    let layers = Layers::new("bar.toml", BUILTIN);
    let config: Config = layers.load()?;
    let bar = Bar::new(config, layers);
    run(bar, theme, Some(source))
}

impl Bar {
    fn new(config: Config, layers: Layers) -> Self {
        Self {
            config,
            layers,
            panels: Vec::new(),
            world: World::default(),
            sys: Snapshot::default(),
            poke: None,
            long_date: false,
            dnd: None,
            missed: 0,
            #[cfg(feature = "bar-tray")]
            tray: TrayState::default(),
            #[cfg(feature = "bar-media")]
            media: MediaState::default(),
            #[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
            menu: MenuState::default(),
            #[cfg(feature = "bar-bluetooth")]
            bluetooth: BluetoothState::default(),
            #[cfg(feature = "bar-cards")]
            cards: cards::Cards::default(),
            #[cfg(feature = "bar-wave")]
            wave: wave::Wave::default(),
            subscribed: false,
            ticks: 0,
        }
    }

    fn start_poll(&mut self, shell: &Shell) {
        let c = &self.config;
        let want = sys::Want {
            cpu: c.uses("cpu") && built("cpu"),
            memory: c.uses("memory") && built("memory"),
            network: c.uses("network") && built("network"),
            battery: c.uses("battery") && built("battery"),
            vpn: c.uses("vpn") && built("vpn"),
            audio: c.uses("audio") && built("audio"),
        };
        // Старый поток кончится сам, когда отпустим его отправитель.
        self.poke = None;
        if want.cpu || want.memory || want.network || want.battery || want.vpn || want.audio {
            let interval = Duration::from_secs_f64(c.interval.clamp(0.25, 60.0));
            self.poke = Some(sys::start(shell.sender(), want, interval));
        }
    }

    /// Слушать звук, если линия есть и ей разрешено идти волной.
    #[cfg(feature = "bar-wave")]
    fn start_wave(&mut self, shell: &Shell) {
        let c = &self.config;
        let on = c.style == Style::Islands && c.line.enabled && c.line.wave;
        self.wave.listen(on, || shell.sender());
    }

    /// Кадр волны: перерисовать панели и, если она ещё идёт, завести
    /// следующий.
    #[cfg(feature = "bar-wave")]
    fn wave_tick(&mut self, shell: &mut Shell) {
        let motion = shell.theme().motion("bar", "wave", "bar");
        if self.wave.step(&self.config.line, &motion, shell.now()) {
            shell.after(wave::frame(&self.config.line), WAVE);
        }
        for panel in &self.panels {
            shell.redraw(panel.id);
        }
    }

    fn tick(&mut self, shell: &mut Shell) {
        if self.config.uses("clock") && built("clock") {
            self.ticks += 1;
            shell.after(
                clock::until_next(self.config.clock.seconds),
                CLOCK | self.ticks,
            );
        }
    }

    /// Панели — ровно на тех мониторах, где должны быть. Новые (при
    /// запуске, на новом мониторе) появляются анимацией `bar.open`, если
    /// `appear`; после перечитанных настроек — сразу.
    fn sync_panels(&mut self, shell: &mut Shell, appear: bool) {
        let outputs: Vec<String> = shell
            .outputs()
            .into_iter()
            .map(|o| o.name)
            .filter(|name| self.config.outputs.is_empty() || self.config.outputs.contains(name))
            .collect();
        self.panels.retain(|p| {
            let keep = outputs.contains(&p.output);
            if !keep {
                shell.close(p.id);
            }
            keep
        });
        #[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
        self.forget_closed_menu(shell);
        #[cfg(feature = "bar-cards")]
        self.forget_closed_card(shell);
        for output in outputs {
            if self.panels.iter().any(|p| p.output == output) {
                continue;
            }
            let mut ui = self.build(shell);
            if appear {
                self.appear(&mut ui, shell);
            }
            let spec = LayerSpec::bar(
                "mercurius-bar",
                self.config.height,
                self.config.position == Position::Bottom,
            )
            .on(Some(output.clone()));
            match shell.open(Spec::Layer(spec), ui) {
                Ok(id) => {
                    info!("панель на {output}");
                    self.panels.push(Panel { output, id });
                }
                Err(e) => warn!("панель на {output}: {e:#}"),
            }
        }
        self.refresh(shell);
        #[cfg(feature = "bar-tray")]
        self.fill_tray(shell);
    }

    /// Новая панель выезжает из-за своего края экрана, проявляясь.
    fn appear(&self, ui: &mut Ui, shell: &Shell) {
        let motion = shell.theme().motion("bar", "open", "bar");
        let edge = f64::from(self.config.height);
        let rise = match self.config.position {
            Position::Top => -edge,
            Position::Bottom => edge,
        };
        ui.set_revealed(0.0);
        ui.reveal(1.0, rise, &motion, shell.now());
    }

    fn close_all(&mut self, shell: &mut Shell) {
        #[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
        self.close_menu(shell, false);
        #[cfg(feature = "bar-cards")]
        self.close_card(shell, false);
        for p in self.panels.drain(..) {
            shell.close(p.id);
        }
    }

    fn build(&self, shell: &Shell) -> Ui {
        let c = &self.config;
        let ui = Ui::new(shell.theme().clone(), "Панель");
        let root = |x: f64, y: f64| Group::row().inset(x, y).align(Align::Stretch);
        let mut ui = match c.style {
            Style::Islands => {
                let ui = ui
                    .transparent()
                    .input_on_plates()
                    .named("bar")
                    .root(root(c.islands.margin.max(0.0), c.plate().0));
                if c.line.enabled {
                    ui.backdrop(Line {
                        #[cfg(feature = "bar-wave")]
                        wave: self.wave.form(),
                    })
                } else {
                    ui
                }
            }
            Style::Solid => ui.root(root(0.0, 0.0)).frame_edge(match c.position {
                Position::Top => Frame::Bottom,
                Position::Bottom => Frame::Top,
            }),
        };
        self.fill(&mut ui);
        ui
    }

    /// Три части с модулями: края делят поровну всё, что осталось от
    /// середины, так что она — ровно посередине экрана.
    fn fill(&self, ui: &mut Ui) {
        let c = &self.config;
        for (side, modules) in c.sides().into_iter().enumerate() {
            // Промежуток модули держат сами, по половине с каждой стороны:
            // схлопнулся модуль — и промежуток с ним.
            let pad = c.gap[side].max(0.0) / 2.0;
            let row = || Group::row().gap(0.0).align(Align::Stretch);
            let (part, plate) = match c.style {
                Style::Islands => (BORDER, row().plate()),
                Style::Solid => (0.0, row()),
            };
            let plate = plate.inset((part + c.padding - pad).max(0.0), 0.0);
            let part = if side == 1 { row() } else { row().share() };
            ui.group(part, |ui| {
                if side == 2 {
                    ui.spacer();
                }
                ui.group(plate, |ui| {
                    for (n, m) in modules.iter().enumerate() {
                        if m == RULE {
                            ui.push(Rule::new(&Config::rule_id(side, n), pad));
                        } else {
                            self.module(ui, m, pad);
                        }
                    }
                });
            });
        }
    }

    /// Видимые черты — по тому, какие модули сейчас видны. `true` — что-то
    /// поменялось.
    fn rules(&self, ui: &mut Ui) -> bool {
        let mut changed = false;
        for (side, modules) in self.config.sides().into_iter().enumerate() {
            let row: Vec<Option<bool>> = (modules.iter())
                .map(|m| (m != RULE).then(|| visible(ui, m)))
                .collect();
            let mut shown = rule::shown(&row).into_iter();
            for (n, _) in row.iter().enumerate().filter(|(_, m)| m.is_none()) {
                let Some(show) = shown.next() else { break };
                if let Some(rule) = ui.get_mut::<Rule>(&Config::rule_id(side, n)) {
                    changed |= rule.show(show);
                }
            }
        }
        changed
    }

    fn module(&self, ui: &mut Ui, name: &str, pad: f64) {
        if !built(name) {
            warn!("панель: модуля «{name}» нет (не собран или неизвестен)");
            return;
        }
        let c = &self.config;
        // Своя команда или карточка — по модулю щёлкают, каким бы он ни был.
        let cell = |id: &str| {
            let cell = Cell::new(id).pad(pad);
            if c.card(id) || !c.on_click(id).is_empty() {
                cell.clickable()
            } else {
                cell
            }
        };
        let label = |cell: Cell, label: &str| match c.label(label) {
            Some(label) => cell.label(label),
            None => cell,
        };
        match name {
            "sigil" => {
                let sigil = cell("sigil").look(Look::SIGIL).ink(Ink::Strong);
                ui.push(sigil.glyph(&c.sigil.glyph).clickable());
            }
            #[cfg(feature = "bar-workspaces")]
            "workspaces" => {
                let style = c.workspaces.style;
                ui.push(workspaces::Workspaces::new("workspaces", style).pad(pad));
            }
            "mode" => {
                ui.push(label(cell("mode"), &c.mode.label));
            }
            "title" => {
                let title = cell("title").look(Look::WINDOW).shrink();
                ui.push(label(title, &c.title.label));
            }
            "clock" => {
                let reserve = if c.clock.seconds { "00:00:00" } else { "00:00" };
                let clock = cell("clock").look(Look::CLOCK).clickable();
                ui.push(label(clock.reserve(reserve), &c.clock.label));
            }
            "keyboard" => {
                ui.push(label(cell("keyboard").clickable(), &c.keyboard.label));
            }
            "audio" => {
                ui.push(label(
                    cell("audio").clickable().reserve("00"),
                    &c.audio.label,
                ));
            }
            "battery" => {
                ui.push(label(cell("battery").reserve("00%"), &c.battery.label));
            }
            "network" => {
                let reserve = if c.network.speed { "↓00K ↑00K" } else { "" };
                ui.push(label(cell("network").reserve(reserve), &c.network.label));
            }
            "vpn" => {
                ui.push(label(cell("vpn"), &c.vpn.label));
            }
            "cpu" => {
                ui.push(label(cell("cpu").reserve("00%"), &c.cpu.label));
            }
            "memory" => {
                ui.push(label(cell("memory").reserve("00%"), &c.memory.label));
            }
            "dnd" => {
                ui.push(cell("dnd").clickable());
            }
            #[cfg(feature = "bar-media")]
            "media" => {
                ui.push(label(
                    cell("media").look(Look::PHRASE).clickable().shrink(),
                    &c.media.label,
                ));
            }
            #[cfg(feature = "bar-bluetooth")]
            "bluetooth" => {
                ui.push(label(
                    cell("bluetooth").clickable().glyph(&c.bluetooth.glyph),
                    &c.bluetooth.label,
                ));
            }
            #[cfg(feature = "bar-tray")]
            "tray" => {
                ui.push(tray_view::TrayIcons::new("tray", c.tray.size, c.tray.gray).pad(pad));
            }
            _ => {}
        }
    }

    /// Обновить все панели по тому, что известно. Перерисовывается только
    /// та, где что-то поменялось: опрос, который ничего не поменял на вид,
    /// кадра не стоит.
    fn refresh(&mut self, shell: &mut Shell) {
        let now = shell.now();
        let time = clock::now();
        let c = &self.config;
        let w = &self.world;
        let s = &self.sys;
        #[cfg(feature = "bar-workspaces")]
        let motion = shell.theme().motion("workspaces", "move", "workspaces");
        for p in &self.panels {
            let Some(ui) = shell.peek(p.id) else { continue };
            let monitor = w.monitors.iter().find(|m| m.name == p.output);
            let mut changed = false;
            let mut set = |id: &str, value: String, ink: Ink| {
                if let Some(cell) = ui.get_mut::<Cell>(id) {
                    changed |= cell.set(value, ink);
                }
            };
            // Режим клавиш.
            set("mode", w.mode.clone().unwrap_or_default(), Ink::Signal);
            // Заголовок.
            let window = w.title(&p.output);
            set(
                "title",
                window
                    .and_then(|w| w.title.as_deref())
                    .map(|t| shorten(t, c.title.max_width))
                    .unwrap_or_default(),
                Ink::Faint,
            );
            // Раскладка.
            let layout = w.keyboard.as_ref().and_then(|k| {
                let name = k.layouts.get(k.active)?;
                (k.layouts.len() > 1).then(|| short_layout(name, &c.keyboard.names))
            });
            set("keyboard", layout.unwrap_or_default(), Ink::Muted);
            // Часы.
            set("clock", time.clock(c.clock.seconds), Ink::Strong);
            // Система.
            set(
                "cpu",
                s.cpu.map(|v| format!("{v:.0}%")).unwrap_or_default(),
                Ink::Full,
            );
            set(
                "memory",
                s.memory.map(|v| format!("{v:.0}%")).unwrap_or_default(),
                Ink::Full,
            );
            match &s.audio {
                Some(a) if a.muted => set("audio", "выкл".into(), Ink::Faint),
                Some(a) => set("audio", a.percent.to_string(), Ink::Full),
                None => set("audio", String::new(), Ink::Full),
            }
            match &s.battery {
                Some(b) => {
                    let ink = if !b.charging && !b.full && b.percent < c.battery.warn {
                        Ink::Signal
                    } else {
                        Ink::Full
                    };
                    set("battery", format!("{}%", b.percent), ink);
                }
                None => set("battery", String::new(), Ink::Full),
            }
            match &s.network {
                Some(n) => match &n.interface {
                    None => set("network", "нет".into(), Ink::Faint),
                    Some(name) if !c.network.speed => set("network", name.clone(), Ink::Full),
                    Some(_) => set(
                        "network",
                        format!("↓{} ↑{}", sys::rate(n.down), sys::rate(n.up)),
                        Ink::Full,
                    ),
                },
                None => set("network", String::new(), Ink::Full),
            }
            // VPN: нет туннелей — ячейки не видно.
            if let Some(cell) = ui.get_mut::<Cell>("vpn") {
                match s.vpn.split_first() {
                    Some((first, rest)) => {
                        let text = if rest.is_empty() {
                            first.clone()
                        } else {
                            format!("{first} +{}", rest.len())
                        };
                        changed |= cell.set_glyph(Some(&c.vpn.glyph));
                        changed |= cell.set(text, Ink::Full);
                    }
                    None => {
                        changed |= cell.set_glyph(None);
                        changed |= cell.set(String::new(), Ink::Full);
                    }
                }
            }
            // Не беспокоить.
            if let Some(cell) = ui.get_mut::<Cell>("dnd") {
                let missed = if c.dnd.badge { self.missed } else { 0 };
                match self.dnd {
                    Some(true) => {
                        let text = match missed {
                            0 => c.dnd.text.clone(),
                            n => format!("{} {n}", c.dnd.text),
                        };
                        changed |= cell.set_glyph(Some(&c.dnd.glyph));
                        changed |= cell.set(text, Ink::Full);
                    }
                    // Пропущенное — числом, приглушённо.
                    Some(false) if missed > 0 => {
                        changed |= cell.set_glyph(Some(&c.dnd.glyph));
                        changed |= cell.set(missed.to_string(), Ink::Faint);
                    }
                    Some(false) if c.dnd.show_off => {
                        changed |= cell.set_glyph(Some(&c.dnd.glyph));
                        changed |= cell.set(String::new(), Ink::Faint);
                    }
                    _ => {
                        changed |= cell.set_glyph(None);
                        changed |= cell.set(String::new(), Ink::Faint);
                    }
                }
            }
            // Плеер: нет плееров — ячейки не видно.
            #[cfg(feature = "bar-media")]
            if let Some(cell) = ui.get_mut::<Cell>("media") {
                match &self.media.now {
                    Some(now) => {
                        let glyph = if now.playing {
                            &c.media.glyph_playing
                        } else {
                            &c.media.glyph_paused
                        };
                        changed |= cell.set_glyph(Some(glyph));
                        let ink = if now.playing { Ink::Muted } else { Ink::Faint };
                        changed |= cell.set(media_text(now, c.media.max_width), ink);
                    }
                    None => {
                        changed |= cell.set_glyph(None);
                        changed |= cell.set(String::new(), Ink::Full);
                    }
                }
            }
            #[cfg(feature = "bar-bluetooth")]
            if let Some(cell) = ui.get_mut::<Cell>("bluetooth") {
                match self.bluetooth.state.bar_text(c.bluetooth.max_name) {
                    // Нет адаптера — ячейки не видно.
                    None => {
                        changed |= cell.set_glyph(None);
                        changed |= cell.set(String::new(), Ink::Faint);
                    }
                    Some((powered, text)) => {
                        changed |= cell.set_glyph(Some(&c.bluetooth.glyph));
                        changed |= cell.set(text, if powered { Ink::Full } else { Ink::Faint });
                    }
                }
            }
            // Подписи, которые зависят от состояния.
            if let Some(cell) = ui.get_mut::<Cell>("title") {
                let app = window
                    .filter(|_| c.title.app)
                    .and_then(|w| w.app_id.as_deref())
                    .map(short_app);
                let label = app.as_deref().or(c.label(&c.title.label));
                changed |= cell.set_label(label);
            }
            if let Some(cell) = ui.get_mut::<Cell>("clock") {
                let date = if self.long_date {
                    time.date_long()
                } else {
                    time.date_short()
                };
                let label = if c.clock.date {
                    Some(date)
                } else {
                    c.label(&c.clock.label).map(String::from)
                };
                changed |= cell.set_label(label.as_deref());
                changed |= cell.set_glyph(c.clock.planet.then(|| clock::planet(time.weekday)));
            }
            if let Some(cell) = ui.get_mut::<Cell>("network") {
                let label = match &s.network {
                    Some(n) if n.wireless && c.network.label == "сеть" => "wi-fi",
                    _ => c.network.label.as_str(),
                };
                changed |= cell.set_label(c.label(label));
            }
            #[cfg(feature = "bar-workspaces")]
            if let Some(ws) = ui.get_mut::<workspaces::Workspaces>("workspaces") {
                let desks = w
                    .workspaces
                    .iter()
                    .filter(|d| d.monitor == p.output)
                    .filter(|d| c.workspaces.empty || d.shown || d.windows > 0)
                    .map(|d| workspaces::Desk {
                        number: d.number,
                        windows: d.windows,
                        shown: d.shown,
                    })
                    .collect();
                changed |= ws.set(desks, monitor.is_some_and(|m| m.focused), now, &motion);
            }
            let _ = monitor;
            changed |= self.rules(ui);
            if changed {
                // Пометить устаревшей: перерисуется.
                shell.ui(p.id);
            }
        }
    }

    /// На сколько точек ниже меню или карточка, пока не видны целиком: к
    /// панели.
    fn menu_rise(&self) -> f64 {
        if self.config.position == Position::Bottom {
            6.0
        } else {
            -6.0
        }
    }

    fn output_of(&self, surface: SurfaceId) -> Option<String> {
        self.panels
            .iter()
            .find(|p| p.id == surface)
            .map(|p| p.output.clone())
    }

    fn act(action: &str) {
        if let Err(e) = alchemist::action(action) {
            warn!("{e:#}");
        }
    }

    fn toggle_mute(&self) {
        crate::audio::toggle_mute();
        self.poke();
    }

    /// Полная дата на часах и обратно.
    fn toggle_date(&mut self, shell: &mut Shell) {
        self.long_date = !self.long_date;
        self.refresh(shell);
    }

    /// Звук поменялся — пусть опрос не ждёт своего срока.
    fn poke(&self) {
        if let Some(poke) = &self.poke {
            let _ = poke.send(());
        }
    }

    /// Соседний стол на мониторе, по колесу.
    fn scroll_workspace(&self, output: &str, steps: f64) {
        let shown = self
            .world
            .workspaces
            .iter()
            .find(|d| d.monitor == output && d.shown)
            .map(|d| d.number);
        let count = self
            .world
            .workspaces
            .iter()
            .filter(|d| d.monitor == output)
            .count();
        let Some(shown) = shown else { return };
        let to = if steps > 0.0 {
            (shown + 1).min(count)
        } else {
            shown.saturating_sub(1).max(1)
        };
        if to != shown {
            focus_workspace(output, to);
        }
    }
}

fn focus_workspace(monitor: &str, number: usize) {
    let request = json!({ "focus-workspace": { "monitor": monitor, "number": number } });
    if let Err(e) = alchemist::request(&request) {
        warn!("{e:#}");
    }
}

/// Плеер на панели: «исполнитель — название», длиннее `max` символов — с
/// «…» (0 — не обрезать).
#[cfg(feature = "bar-media")]
fn media_text(now: &media::Now, max: usize) -> String {
    let full = match (now.artist.trim(), now.title.trim()) {
        ("", title) => title.to_string(),
        (artist, "") => artist.to_string(),
        (artist, title) => format!("{artist} — {title}"),
    };
    shorten(&full, max)
}

/// Не длиннее `max` символов, обрезанное — с «…»; 0 — как есть.
fn shorten(text: &str, max: usize) -> String {
    if max == 0 || text.chars().count() <= max {
        return text.into();
    }
    let cut: String = text.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

/// Виден ли модуль на панели `ui` сейчас: пустые места не занимают.
fn visible(ui: &mut Ui, module: &str) -> bool {
    match module {
        #[cfg(feature = "bar-workspaces")]
        "workspaces" => (ui.get_mut::<workspaces::Workspaces>(module)).is_some_and(|w| w.visible()),
        #[cfg(feature = "bar-tray")]
        "tray" => (ui.get_mut::<tray_view::TrayIcons>(module)).is_some_and(|t| t.visible()),
        _ => (ui.get_mut::<Cell>(module)).is_some_and(|c| c.visible()),
    }
}

/// «org.gnome.Nautilus» → «nautilus», «org.telegram.desktop» → «telegram»,
/// «firefox» → «firefox».
fn short_app(app_id: &str) -> String {
    const GENERIC: [&str; 6] = ["desktop", "app", "application", "client", "gui", "bin"];
    let name = app_id
        .rsplit('.')
        .find(|part| !part.is_empty() && !GENERIC.contains(&part.to_lowercase().as_str()))
        .unwrap_or(app_id);
    name.to_lowercase()
}

/// Файл сервера уведомлений рядом с его сокетом: `sock` или `dnd`.
fn notify_file(extension: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    Some(PathBuf::from(dir).join(format!("mercurius-notify.{display}.{extension}")))
}

/// Сказать серверу уведомлений слово. Ответ не ждём: файл поменяется —
/// значок тоже.
fn notify_say(line: &str) {
    if let Some(path) = notify_file("sock")
        && let Ok(mut stream) = std::os::unix::net::UnixStream::connect(path)
    {
        use std::io::Write;
        let _ = stream.write_all(format!("{line}\n").as_bytes());
    }
}

impl Bar {
    fn read_dnd(&mut self) {
        let text = notify_file("dnd").and_then(|p| std::fs::read_to_string(p).ok());
        let mut lines = text.as_deref().unwrap_or_default().lines();
        self.dnd = text
            .is_some()
            .then(|| lines.next().is_some_and(|l| l.trim() == "on"));
        self.missed = lines
            .next()
            .and_then(|l| l.trim().parse().ok())
            .unwrap_or(0);
    }
}

/// Плеер: поток шины и что он последним прислал.
#[cfg(feature = "bar-media")]
#[derive(Default)]
struct MediaState {
    asks: Option<StdSender<media::Ask>>,
    now: Option<media::Now>,
    /// Из каких плееров выбрать (правый щелчок).
    players: Vec<media::Choice>,
    /// Плееры открытого меню по именам на шине (id пункта — номер здесь):
    /// список сменится, пока меню открыто, — выберется всё равно тот.
    menu: Vec<String>,
}

#[cfg(feature = "bar-media")]
impl Bar {
    fn media_ask(&self, ask: media::Ask) {
        if let Some(asks) = &self.media.asks {
            let _ = asks.send(ask);
        }
    }

    /// Правый щелчок по плееру: меню плееров, показанный отмечен.
    fn media_menu(&mut self, shell: &mut Shell, surface: SurfaceId, cell: Rect) {
        let entries: Vec<menu::Entry> = (self.media.players.iter().enumerate())
            .map(|(i, p)| {
                let playing = media_text(&p.now, 32);
                let label = if playing.is_empty() {
                    p.label.clone()
                } else {
                    format!("{} · {playing}", p.label)
                };
                menu::Entry {
                    id: i as i32,
                    label,
                    enabled: true,
                    separator: false,
                    toggle: Some(p.shown),
                    children: Vec::new(),
                }
            })
            .collect();
        if entries.is_empty() {
            return;
        }
        self.media.menu = self.media.players.iter().map(|p| p.name.clone()).collect();
        self.menu.clicked = Some((surface, cell));
        self.open_menu(shell, MenuOwner::Media, String::new(), entries);
    }
}

/// Трей: поток шины, значки от него, найденные картинки и меню на экране.
#[cfg(feature = "bar-tray")]
#[derive(Default)]
struct TrayState {
    asks: Option<StdSender<tray::Ask>>,
    items: Vec<tray::Item>,
    icons: Option<mercurius::icons::Icons>,
}

/// Чьё меню на экране.
#[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuOwner {
    #[cfg(feature = "bar-tray")]
    Tray,
    #[cfg(feature = "bar-bluetooth")]
    Bluetooth,
    #[cfg(feature = "bar-media")]
    Media,
}

#[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
impl MenuOwner {
    /// Имя для анимаций: `#tray.open` в теме.
    fn name(self) -> &'static str {
        match self {
            #[cfg(feature = "bar-tray")]
            MenuOwner::Tray => "tray",
            #[cfg(feature = "bar-bluetooth")]
            MenuOwner::Bluetooth => "bluetooth",
            #[cfg(feature = "bar-media")]
            MenuOwner::Media => "media",
        }
    }
}

/// Поля под тень вокруг меню и карточек модулей.
const MENU_SHADOW: u32 = 20;
/// Зазор между плашкой и меню (карточкой), между меню и подменю.
const MENU_GAP: i32 = 6;
#[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
const SUBMENU_GAP: f64 = 4.0;

/// Меню на экране — одно на всю панель: трея, Bluetooth или плееров.
/// Каждый открытый уровень — своё всплывающее.
#[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
#[derive(Default)]
struct MenuState {
    /// Чьё меню и ключ владельца (значок трея).
    owner: Option<(MenuOwner, String)>,
    /// Все пункты, с подменю.
    entries: Vec<menu::Entry>,
    /// Открытые уровни снизу вверх: поверхность и путь к её пунктам.
    levels: Vec<(SurfaceId, Vec<usize>)>,
    /// Где щёлкнули последний раз: панель и ячейка — меню встанет у неё.
    clicked: Option<(SurfaceId, Rect)>,
    /// Наведение ждёт задержки: уровень, строка и номер таймера.
    hover: Option<(usize, usize, u64)>,
    hovers: u64,
}

/// Bluetooth: поток шины, состояние от него и просьбы меню на экране.
#[cfg(feature = "bar-bluetooth")]
#[derive(Default)]
struct BluetoothState {
    asks: Option<StdSender<bluetooth::Ask>>,
    state: bluetooth::State,
    /// Что делает каждый пункт открытого меню (id пункта — номер здесь).
    menu: Vec<bluetooth::Ask>,
}

/// Значок `name` в своей папке программы (IconThemePath): SVG, иначе PNG.
#[cfg(feature = "bar-tray")]
fn find_in(dir: &std::path::Path, name: &str, depth: usize) -> Option<PathBuf> {
    let svg = dir.join(format!("{name}.svg"));
    if svg.is_file() {
        return Some(svg);
    }
    let png = dir.join(format!("{name}.png"));
    if png.is_file() {
        return Some(png);
    }
    if depth == 0 {
        return None;
    }
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    // «64x64» раньше «16x16»: крупнее — чётче при уменьшении.
    dirs.sort_by_key(|p| std::cmp::Reverse(p.file_name().map(|n| n.len()).unwrap_or(0)));
    dirs.iter().find_map(|d| find_in(d, name, depth - 1))
}

#[cfg(feature = "bar-tray")]
impl Bar {
    fn tray_icon(&mut self, theme: &str, item: &tray::Item) -> Option<mercurius::icons::AppIcon> {
        use mercurius::icons::{AppIcon, Icons};
        let icons = self.tray.icons.get_or_insert_with(|| Icons::new(theme));
        if !item.icon_name.is_empty() {
            if !item.theme_path.is_empty()
                && let Some(path) =
                    find_in(std::path::Path::new(&item.theme_path), &item.icon_name, 4)
                && let Some(icon) = icons.app(&path.to_string_lossy())
            {
                return Some(icon);
            }
            if let Some(icon) = icons.app(&item.icon_name) {
                return Some(icon);
            }
        }
        let (w, h, data) = item.pixmap.as_ref()?;
        let mut color = vello_cpu::Pixmap::new(*w as u16, *h as u16);
        color.data_as_u8_slice_mut().copy_from_slice(data);
        let mut gray = color.clone();
        for px in gray.data_as_u8_slice_mut().chunks_exact_mut(4) {
            let y =
                (0.2126 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.0722 * f64::from(px[2]))
                    .round() as u8;
            px[..3].fill(y);
        }
        Some(AppIcon::Image {
            color: std::sync::Arc::new(color),
            gray: std::sync::Arc::new(gray),
        })
    }

    /// Значки — во все панели.
    fn fill_tray(&mut self, shell: &mut Shell) {
        let theme = shell.theme().icons.theme.clone();
        let passive = self.config.tray.passive;
        let items: Vec<tray::Item> = self
            .tray
            .items
            .iter()
            .filter(|i| passive || i.status != "Passive")
            .cloned()
            .collect();
        let shown: Vec<tray_view::Icon> = items
            .iter()
            .map(|i| tray_view::Icon {
                key: i.key.clone(),
                title: i.title.clone(),
                icon: self.tray_icon(&theme, i),
                attention: i.status == "NeedsAttention",
            })
            .collect();
        for p in &self.panels {
            let Some(ui) = shell.ui(p.id) else { continue };
            if let Some(t) = ui.get_mut::<tray_view::TrayIcons>("tray") {
                t.set_icons(shown.clone());
                self.rules(ui);
            }
        }
    }

    /// Щелчок по значку `i`: `None` — левой кнопкой.
    fn tray_click(
        &mut self,
        shell: &mut Shell,
        surface: SurfaceId,
        i: usize,
        button: Option<Button>,
    ) {
        let Some(t) = shell
            .peek(surface)
            .and_then(|ui| ui.get_mut::<tray_view::TrayIcons>("tray"))
        else {
            return;
        };
        let (Some(key), Some(rect)) = (t.key(i).map(String::from), t.rect(i)) else {
            return;
        };
        self.menu.clicked = Some((surface, rect));
        let (x, y) = (rect.center().x as i32, rect.y1 as i32);
        let ask = match button {
            None => tray::Ask::Activate(key, x, y),
            Some(Button::Middle) => tray::Ask::Secondary(key, x, y),
            Some(Button::Right) => tray::Ask::Context(key, x, y),
        };
        if let Some(asks) = &self.tray.asks {
            let _ = asks.send(ask);
        }
    }

    fn tray_scroll(&mut self, shell: &mut Shell, surface: SurfaceId, steps: f64) {
        let key = shell
            .peek(surface)
            .and_then(|ui| ui.get_mut::<tray_view::TrayIcons>("tray"))
            .and_then(|t| t.hovered().and_then(|i| t.key(i).map(String::from)));
        if let (Some(key), Some(asks)) = (key, &self.tray.asks) {
            // Вверх — положительное, как у Qt: колесо от себя.
            let _ = asks.send(tray::Ask::Scroll(key, (-steps * 120.0) as i32));
        }
    }
}

#[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
impl Bar {
    /// Уровень меню на поверхности `surface`.
    fn menu_level(&self, surface: SurfaceId) -> Option<usize> {
        self.menu.levels.iter().position(|(id, _)| *id == surface)
    }

    /// Виджет уровня `level`, чтобы поменять (уровень перерисуется).
    fn menu_widget<'a>(&self, shell: &'a mut Shell, level: usize) -> Option<&'a mut menu::Menu> {
        let (id, _) = self.menu.levels.get(level)?;
        shell.ui(*id)?.get_mut::<menu::Menu>("menu")
    }

    /// Виджет уровня `level` — узнать что-то, не перерисовывая.
    fn menu_peek<'a>(&self, shell: &'a mut Shell, level: usize) -> Option<&'a mut menu::Menu> {
        let (id, _) = self.menu.levels.get(level)?;
        shell.peek(*id)?.get_mut::<menu::Menu>("menu")
    }

    /// Закрыть меню целиком: `animated` — гаснет (выбрали пункт, Esc),
    /// иначе сразу.
    fn close_menu(&mut self, shell: &mut Shell, animated: bool) {
        let owner = self.menu.owner.take();
        if let Some(&(root, _)) = self.menu.levels.first() {
            if animated {
                let name = owner.map_or("menu", |(o, _)| o.name());
                let motion = shell.theme().motion("menu", "close", name);
                shell.dismiss(root, self.menu_rise(), &motion);
            } else {
                shell.close(root);
            }
        }
        self.menu.levels.clear();
        self.menu.entries.clear();
        self.menu.hover = None;
    }

    /// Панель с меню закрылась — и меню с ней.
    fn forget_closed_menu(&mut self, shell: &mut Shell) {
        if let Some(&(root, _)) = self.menu.levels.first()
            && !shell.is_open(root)
        {
            self.close_menu(shell, false);
        }
    }

    /// Закрыть уровни выше `level`: подменю, открытые от него.
    fn close_menu_above(&mut self, shell: &mut Shell, level: usize) {
        while self.menu.levels.len() > level + 1 {
            if let Some((id, _)) = self.menu.levels.pop() {
                shell.close(id);
            }
        }
        if let Some(m) = self.menu_widget(shell, level) {
            m.set_open(None);
        }
    }

    /// Меню `owner` с пунктами `entries` — под ячейкой, по которой щёлкнули
    /// (над ней, если панель внизу).
    fn open_menu(
        &mut self,
        shell: &mut Shell,
        owner: MenuOwner,
        key: String,
        entries: Vec<menu::Entry>,
    ) {
        self.close_menu(shell, false);
        #[cfg(feature = "bar-cards")]
        self.close_card(shell, false);
        let Some((panel, cell)) = self.menu.clicked else {
            return;
        };
        let bottom = self.config.position == Position::Bottom;
        let (side, gap) = if bottom {
            (Side::Above, -MENU_GAP)
        } else {
            (Side::Below, MENU_GAP)
        };
        self.menu.owner = Some((owner, key));
        self.menu.entries = entries;
        let rise = self.menu_rise();
        // Якорь — ячейка во всю высоту плашки: меню встаёт от её края.
        let (y0, y1) = self.config.plate();
        let anchor = Rect::new(cell.x0, y0, cell.x1, y1);
        if self
            .open_level(shell, panel, anchor, side, (0, gap), rise, Vec::new())
            .is_none()
        {
            self.close_menu(shell, false);
        }
    }

    /// Открыть уровень `path` всплывающим от `parent` у прямоугольника
    /// `anchor`.
    #[allow(clippy::too_many_arguments)]
    fn open_level(
        &mut self,
        shell: &mut Shell,
        parent: SurfaceId,
        anchor: Rect,
        side: Side,
        offset: (i32, i32),
        rise: f64,
        path: Vec<usize>,
    ) -> Option<SurfaceId> {
        let entries = menu::level(&self.menu.entries, &path)?;
        let now = shell.now();
        let mut ui = Ui::new(shell.theme().clone(), "Меню")
            .transparent()
            .root(Group::column().padding(0.0).gap(0.0));
        ui.push(menu::Menu::new("menu", entries, f64::from(MENU_SHADOW)));
        let (w, h) = ui.measure("menu", now)?;
        let name = self.menu.owner.as_ref().map_or("menu", |(o, _)| o.name());
        let motion = shell.theme().motion("menu", "open", name);
        // Появится с первым кадром: см. `Ui::reveal`.
        ui.appear("menu", None, rise, &motion, now);
        let spec = PopupSpec {
            parent,
            anchor,
            side,
            width: w.ceil() as u32,
            height: h.ceil() as u32,
            offset,
            shadow: MENU_SHADOW,
            grab: true,
        };
        match shell.open(Spec::Popup(spec), ui) {
            Ok(id) => {
                self.menu.levels.push((id, path));
                Some(id)
            }
            Err(e) => {
                warn!("панель: меню: {e:#}");
                None
            }
        }
    }

    /// Подменю пункта в строке `row` уровня `level` — сбоку от пункта.
    /// `first` — сразу встать на его первый пункт (открыли с клавиатуры).
    fn open_submenu(&mut self, shell: &mut Shell, level: usize, row: usize, first: bool) {
        let Some((parent, path)) = self.menu.levels.get(level).cloned() else {
            return;
        };
        let Some((index, anchor)) = self
            .menu_peek(shell, level)
            .and_then(|m| Some((m.entry(row)?, m.anchor(row)?)))
        else {
            return;
        };
        let mut sub = path;
        sub.push(index);
        let open = self
            .menu
            .levels
            .get(level + 1)
            .is_some_and(|(_, p)| *p == sub);
        if !open {
            self.close_menu_above(shell, level);
            if menu::level(&self.menu.entries, &sub).is_none_or(<[menu::Entry]>::is_empty) {
                return;
            }
            // Зазор — в самом якоре, а не в сдвиге: перенесёт композитор
            // подменю налево — зазор тот же. Первая строка — вровень с
            // пунктом. Этот уровень уже перенесён налево (не влез у края) —
            // следующий тоже налево, а не обратно поверх прежних.
            let anchor = anchor.inflate(SUBMENU_GAP, 0.0);
            let offset = (0, -(menu::FIRST_ROW as i32));
            let side = if level > 0 && shell.placed(parent).is_some_and(|(x, _)| x < 0) {
                Side::Left
            } else {
                Side::Right
            };
            if self
                .open_level(shell, parent, anchor, side, offset, 0.0, sub)
                .is_none()
            {
                return;
            }
            if let Some(m) = self.menu_widget(shell, level) {
                m.set_open(Some(row));
            }
        }
        if first && let Some(m) = self.menu_widget(shell, level + 1) {
            m.step(true);
        }
    }

    /// Курсор на строке `row` уровня `level`: подменю — после задержки,
    /// если он там задержится (проехать мимо пунктов к подменю можно).
    fn menu_hover(&mut self, shell: &mut Shell, level: usize, row: usize) {
        self.menu.hovers += 1;
        self.menu.hover = Some((level, row, self.menu.hovers));
        let delay = Duration::from_millis(self.config.menu.submenu_delay);
        shell.after(delay, MENU_HOVER | self.menu.hovers);
    }

    /// Задержка наведения вышла: курсор всё там же — открыть его подменю
    /// (или закрыть чужое).
    fn menu_hover_done(&mut self, shell: &mut Shell, token: u64) {
        let Some((level, row, n)) = self.menu.hover else {
            return;
        };
        if token != MENU_HOVER | n {
            return;
        }
        self.menu.hover = None;
        let Some(m) = self.menu_peek(shell, level) else {
            return;
        };
        if m.hovered() != Some(row) {
            return;
        }
        if m.submenu(row) {
            self.open_submenu(shell, level, row, false);
        } else {
            self.close_menu_above(shell, level);
        }
    }

    /// Строку `row` уровня `level` выбрали: подменю — открыть, пункт —
    /// сделать.
    fn menu_activate(&mut self, shell: &mut Shell, level: usize, row: usize, by_key: bool) {
        let Some(m) = self.menu_peek(shell, level) else {
            return;
        };
        if m.submenu(row) {
            return self.open_submenu(shell, level, row, by_key);
        }
        let Some(index) = m.entry(row) else {
            return;
        };
        let Some(path) = self.menu.levels.get(level).map(|(_, p)| p) else {
            return;
        };
        let Some(entry) = menu::level(&self.menu.entries, path).and_then(|l| l.get(index)) else {
            return;
        };
        let id = entry.id;
        self.menu_pick(shell, id);
    }

    /// Пункт `entry` выбран: сказать владельцу, меню — погасить.
    fn menu_pick(&mut self, shell: &mut Shell, entry: i32) {
        let Some((owner, key)) = self.menu.owner.clone() else {
            return;
        };
        match owner {
            #[cfg(feature = "bar-tray")]
            MenuOwner::Tray => {
                if let Some(asks) = &self.tray.asks {
                    let _ = asks.send(tray::Ask::Clicked(key, entry));
                }
            }
            #[cfg(feature = "bar-bluetooth")]
            MenuOwner::Bluetooth => {
                let ask = usize::try_from(entry)
                    .ok()
                    .and_then(|i| self.bluetooth.menu.get(i).cloned());
                if let (Some(ask), Some(asks)) = (ask, &self.bluetooth.asks) {
                    let _ = asks.send(ask);
                }
            }
            #[cfg(feature = "bar-media")]
            MenuOwner::Media => {
                let name = usize::try_from(entry)
                    .ok()
                    .and_then(|i| self.media.menu.get(i).cloned());
                if let Some(name) = name {
                    self.media_ask(media::Ask::Pick(name));
                }
            }
        }
        let _ = key;
        self.close_menu(shell, true);
    }

    fn menu_response(&mut self, shell: &mut Shell, level: usize, response: Response) {
        match response {
            Response::Selected(row) => self.menu_activate(shell, level, row, false),
            Response::Hovered(row) => self.menu_hover(shell, level, row),
            _ => {}
        }
    }

    /// Клавиша, пока меню открыто: всегда о верхнем уровне.
    fn menu_key(&mut self, shell: &mut Shell, key: &mercurius::widget::Key) -> bool {
        use menu::KeyAction;
        let depth = self.menu.levels.len();
        let Some(top) = depth.checked_sub(1) else {
            return false;
        };
        let Some(m) = self.menu_peek(shell, top) else {
            return false;
        };
        let row = m.hovered();
        let selected = row.map(|r| m.submenu(r));
        match menu::key_action(key.name, depth, selected) {
            KeyAction::Step(down) => {
                if let Some(m) = self.menu_widget(shell, top) {
                    m.step(down);
                }
            }
            KeyAction::Open | KeyAction::Pick => {
                if let Some(row) = row {
                    self.menu_activate(shell, top, row, true);
                }
            }
            KeyAction::Back => {
                self.close_menu_above(shell, top - 1);
                if let Some(m) = self.menu_widget(shell, top - 1) {
                    let open = m.open_row().or(m.hovered());
                    m.select(open);
                }
            }
            KeyAction::Close => self.close_menu(shell, true),
            KeyAction::Ignore => return false,
        }
        true
    }

    /// Композитор убрал уровень (щелчок мимо) — его и всё, что выше.
    fn menu_closed(&mut self, shell: &mut Shell, level: usize) {
        if level == 0 {
            return self.close_menu(shell, false);
        }
        self.close_menu_above(shell, level - 1);
    }
}

#[cfg(feature = "bar-bluetooth")]
impl Bar {
    /// Щелчок по ячейке: меню сопряжённых устройств под ней.
    fn bluetooth_menu(&mut self, shell: &mut Shell, surface: SurfaceId) {
        let Some(rect) = shell
            .peek(surface)
            .and_then(|ui| ui.get_mut::<Cell>("bluetooth"))
            .map(|c| c.rect())
        else {
            return;
        };
        let (entries, asks) = self.bluetooth.state.menu();
        if entries.is_empty() {
            return;
        }
        self.bluetooth.menu = asks;
        self.menu.clicked = Some((surface, rect));
        self.open_menu(shell, MenuOwner::Bluetooth, String::new(), entries);
    }
}

/// Сообщения от потока событий Alchemist.
struct FromAlchemist(Event);

impl Program for Bar {
    fn start(&mut self, shell: &mut Shell) {
        for watch in self.layers.watch() {
            shell.watch(watch, CONFIG);
        }
        let c = &self.config;
        let needs = ["workspaces", "mode", "title", "keyboard"]
            .iter()
            .any(|m| c.uses(m) && built(m));
        if needs && !self.subscribed {
            alchemist::subscribe(shell.sender(), FromAlchemist);
            self.subscribed = true;
        }
        if self.config.uses("dnd")
            && built("dnd")
            && let Some(path) = notify_file("dnd")
        {
            match sal::Watch::file(&path) {
                Ok(watch) => shell.watch(watch, DND),
                Err(e) => warn!("панель: {}: {e}", path.display()),
            }
            self.read_dnd();
        }
        #[cfg(feature = "bar-tray")]
        if self.config.uses("tray") && self.tray.asks.is_none() {
            let size = (self.config.tray.size * 2.0).round() as u32;
            self.tray.asks = Some(tray::start(shell.sender(), size));
        }
        #[cfg(feature = "bar-media")]
        if self.config.uses("media") && self.media.asks.is_none() {
            self.media.asks = Some(media::start(shell.sender()));
        }
        #[cfg(feature = "bar-bluetooth")]
        if self.config.uses("bluetooth") && self.bluetooth.asks.is_none() {
            self.bluetooth.asks = Some(bluetooth::start(shell.sender(), bluetooth::Bus::System));
        }
        self.start_poll(shell);
        #[cfg(feature = "bar-wave")]
        self.start_wave(shell);
        self.tick(shell);
        self.sync_panels(shell, true);
    }

    fn outputs_changed(&mut self, shell: &mut Shell) {
        self.sync_panels(shell, true);
    }

    fn closed(&mut self, shell: &mut Shell, surface: SurfaceId) {
        #[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
        if let Some(level) = self.menu_level(surface) {
            return self.menu_closed(shell, level);
        }
        #[cfg(feature = "bar-cards")]
        if self.is_card(surface) {
            return self.close_card(shell, false);
        }
        shell.close(surface);
        self.panels.retain(|p| p.id != surface);
        #[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
        self.forget_closed_menu(shell);
        #[cfg(feature = "bar-cards")]
        self.forget_closed_card(shell);
    }

    fn response(&mut self, shell: &mut Shell, surface: SurfaceId, id: &str, response: Response) {
        #[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
        if let Some(level) = self.menu_level(surface) {
            return self.menu_response(shell, level, response);
        }
        #[cfg(feature = "bar-cards")]
        if self.is_card(surface) {
            return self.card_response(shell, surface, id, &response);
        }
        let Some(output) = self.output_of(surface) else {
            return;
        };
        let command = self.config.on_click(id);
        if matches!(response, Response::Clicked | Response::Selected(_)) && !command.is_empty() {
            alchemist::spawn(&["sh".into(), "-c".into(), command.into()]);
            return;
        }
        #[cfg(feature = "bar-cards")]
        if response == Response::Clicked && self.config.card(id) {
            return self.open_card(shell, surface, id);
        }
        match (id, response) {
            ("sigil", Response::Clicked) => {
                let exe = std::env::current_exe()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| "mercurius".into());
                alchemist::spawn(&[exe, "launcher".into()]);
            }
            ("workspaces", Response::Selected(n)) => focus_workspace(&output, n),
            ("workspaces", Response::Changed(steps)) => self.scroll_workspace(&output, steps),
            ("keyboard", Response::Clicked) => Self::act("keyboard-layout next"),
            ("keyboard", Response::Changed(steps)) => Self::act(if steps > 0.0 {
                "keyboard-layout next"
            } else {
                "keyboard-layout prev"
            }),
            ("audio", Response::Clicked) => self.toggle_mute(),
            ("audio", Response::Changed(steps)) => {
                let audio = &self.config.audio;
                crate::audio::change(steps < 0.0, audio.step, audio.max);
                self.poke();
            }
            ("clock", Response::Clicked) => self.toggle_date(shell),
            #[cfg(feature = "bar-bluetooth")]
            ("bluetooth", Response::Clicked) => self.bluetooth_menu(shell, surface),
            #[cfg(feature = "bar-tray")]
            ("tray", Response::Selected(i)) => self.tray_click(shell, surface, i, None),
            #[cfg(feature = "bar-tray")]
            ("tray", Response::Changed(steps)) => self.tray_scroll(shell, surface, steps),
            #[cfg(feature = "bar-media")]
            ("media", Response::Clicked) => self.media_ask(media::Ask::PlayPause),
            #[cfg(feature = "bar-media")]
            ("media", Response::Changed(steps)) => self.media_ask(if steps > 0.0 {
                media::Ask::Next
            } else {
                media::Ask::Previous
            }),
            // Левый щелчок — центр уведомлений, правый — «не беспокоить».
            ("dnd", Response::Clicked) => notify_say("center toggle"),
            _ => {}
        }
    }

    fn click(&mut self, shell: &mut Shell, surface: SurfaceId, at: Point, button: Button) {
        // Правый щелчок — то, что левый делал до карточек и центра
        // уведомлений: выключить звук, показать полную дату, «не
        // беспокоить».
        let hit = (button == Button::Right)
            .then(|| shell.peek(surface))
            .flatten()
            .and_then(|ui| {
                ["audio", "clock", "dnd"]
                    .into_iter()
                    .find(|id| ui.get_mut::<Cell>(id).is_some_and(|c| c.contains(at)))
            });
        match hit {
            Some("audio") => self.toggle_mute(),
            Some("clock") => self.toggle_date(shell),
            Some("dnd") if self.config.on_click("dnd").is_empty() => notify_say("dnd toggle"),
            _ => {}
        }
        // Правый щелчок на плеере: меню плееров.
        #[cfg(feature = "bar-media")]
        if button == Button::Right
            && self.media.now.is_some()
            && let Some(cell) = shell
                .peek(surface)
                .and_then(|ui| ui.get_mut::<Cell>("media"))
                .filter(|cell| cell.contains(at))
                .map(|cell| cell.rect())
        {
            self.media_menu(shell, surface, cell);
        }
        #[cfg(feature = "bar-tray")]
        {
            let hit = shell
                .peek(surface)
                .and_then(|ui| ui.get_mut::<tray_view::TrayIcons>("tray"))
                .and_then(|t| t.at(at));
            if let Some(i) = hit {
                self.tray_click(shell, surface, i, Some(button));
            }
        }
    }

    fn key(&mut self, shell: &mut Shell, _: SurfaceId, key: &mercurius::widget::Key) -> bool {
        // Клавиатура у меню (shell отдаёт её верхнему всплывающему).
        #[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
        if !self.menu.levels.is_empty() {
            return self.menu_key(shell, key);
        }
        #[cfg(feature = "bar-cards")]
        if self.card_key(shell, key) {
            return true;
        }
        false
    }

    fn timer(&mut self, shell: &mut Shell, token: u64) {
        #[cfg(any(feature = "bar-tray", feature = "bar-bluetooth", feature = "bar-media"))]
        if token & MENU_HOVER != 0 {
            return self.menu_hover_done(shell, token);
        }
        #[cfg(feature = "bar-wave")]
        if token == WAVE {
            return self.wave_tick(shell);
        }
        if token == CLOCK | self.ticks {
            self.refresh(shell);
            self.tick(shell);
            #[cfg(feature = "bar-cards")]
            self.card_tick(shell);
        }
    }

    fn message(&mut self, shell: &mut Shell, message: Box<dyn std::any::Any + Send>) {
        let message = match message.downcast::<FromAlchemist>() {
            Ok(event) => {
                self.world.apply(event.0);
                self.refresh(shell);
                return;
            }
            Err(other) => other,
        };
        #[allow(unused_mut)]
        let mut message = match message.downcast::<Polled>() {
            Ok(polled) => {
                self.sys = polled.0;
                self.refresh(shell);
                return;
            }
            Err(other) => other,
        };
        #[cfg(feature = "bar-wave")]
        {
            message = match message.downcast::<wave::Heard>() {
                Ok(sound) => {
                    // Слой выключен — и кадров нет.
                    let moves = shell.theme().motion("bar", "wave", "bar");
                    if !moves.length().is_zero()
                        && self.wave.heard(&self.config.line, &sound, shell.now())
                    {
                        shell.after(wave::frame(&self.config.line), WAVE);
                    }
                    return;
                }
                Err(other) => other,
            };
        }
        #[cfg(feature = "bar-cards")]
        {
            message = match message.downcast::<cards::Fresh>() {
                Ok(fresh) => return self.card_fresh(shell, *fresh),
                Err(other) => other,
            };
        }
        #[cfg(feature = "bar-media")]
        {
            message = match message.downcast::<media::Playing>() {
                Ok(playing) => {
                    self.media.now = playing.now;
                    self.media.players = playing.players;
                    self.refresh(shell);
                    return;
                }
                Err(other) => other,
            };
        }
        #[cfg(feature = "bar-tray")]
        {
            message = match message.downcast::<tray::Items>() {
                Ok(items) => {
                    self.tray.items = items.0;
                    self.fill_tray(shell);
                    return;
                }
                Err(other) => other,
            };
            match message.downcast::<tray::MenuReady>() {
                Ok(ready) => {
                    self.open_menu(shell, MenuOwner::Tray, ready.key, ready.entries);
                    return;
                }
                Err(other) => message = other,
            }
        }
        #[cfg(feature = "bar-bluetooth")]
        if let Ok(changed) = message.downcast::<bluetooth::Changed>() {
            self.bluetooth.state = changed.0;
            self.refresh(shell);
            return;
        }
        let _ = message;
    }

    fn watched(&mut self, shell: &mut Shell, token: u64) {
        if token == DND {
            self.read_dnd();
            self.refresh(shell);
            return;
        }
        if token != CONFIG {
            return;
        }
        match self.layers.reload::<Config>() {
            Ok(None) => {}
            Ok(Some(config)) => {
                info!("панель: настройки перечитаны");
                self.config = config;
                self.close_all(shell);
                if !self.subscribed {
                    alchemist::subscribe(shell.sender(), FromAlchemist);
                    self.subscribed = true;
                }
                self.start_poll(shell);
                #[cfg(feature = "bar-wave")]
                self.start_wave(shell);
                self.tick(shell);
                self.sync_panels(shell, false);
            }
            Err(e) => warn!("панель: настройки не перечитать: {e:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_config_parses_and_every_module_is_known() {
        let config: Config = Layers::with_user(BUILTIN, PathBuf::from("/nonexistent"))
            .load()
            .unwrap();
        for m in [&config.left, &config.center, &config.right]
            .into_iter()
            .flatten()
        {
            assert!(
                matches!(
                    m.as_str(),
                    RULE | "sigil"
                        | "workspaces"
                        | "mode"
                        | "title"
                        | "clock"
                        | "keyboard"
                        | "audio"
                        | "battery"
                        | "network"
                        | "vpn"
                        | "cpu"
                        | "memory"
                        | "dnd"
                        | "tray"
                        | "media"
                        | "bluetooth"
                ),
                "{m}"
            );
        }
    }

    pub(super) fn bar(user: &str) -> Bar {
        let mut table: toml::Table = toml::from_str(BUILTIN).unwrap();
        for (key, value) in toml::from_str::<toml::Table>(user).unwrap() {
            match (table.get_mut(&key), value) {
                (Some(toml::Value::Table(was)), toml::Value::Table(over)) => was.extend(over),
                (_, value) => {
                    table.insert(key, value);
                }
            }
        }
        let layers = Layers::with_user(BUILTIN, PathBuf::from("/nonexistent"));
        Bar::new(table.try_into().unwrap(), layers)
    }

    fn frame(ui: &mut Ui) {
        ui.resize(2560.0, 40.0);
        let mut painter = mercurius::paint::Painter::new();
        painter.begin(2560, 40, 1.0);
        ui.paint(&mut painter, Duration::ZERO);
    }

    /// Панель `bar` с надписями `texts` на ячейках.
    fn filled(bar: &Bar, texts: &[(&str, &str)]) -> Ui {
        let mut ui = Ui::new(mercurius::theme::Theme::default(), "test").transparent();
        let c = &bar.config;
        let x = if c.style == Style::Islands {
            c.islands.margin
        } else {
            0.0
        };
        ui = ui.root(Group::row().inset(x, c.plate().0).align(Align::Stretch));
        bar.fill(&mut ui);
        for (id, text) in texts {
            ui.get_mut::<Cell>(id).unwrap().set(*text, Ink::Full);
        }
        bar.rules(&mut ui);
        frame(&mut ui);
        ui
    }

    fn place(ui: &mut Ui, id: &str) -> Rect {
        ui.get_mut::<Cell>(id).unwrap().rect()
    }

    #[test]
    fn islands_stand_where_they_are_drawn() {
        let texts = [("clock", "21:22"), ("cpu", "4%"), ("keyboard", "EN")];
        let mut ui = filled(&bar(""), &texts);
        // Знак: плашка с 10, рамка 1 и отступ 14 — без своей половины
        // промежутка (16 / 2). По высоте — вся плашка.
        let sigil = place(&mut ui, "sigil");
        assert_eq!((sigil.x0, sigil.y0, sigil.y1), (17.0, 6.0, 34.0));
        let clock = place(&mut ui, "clock");
        assert!((clock.center().x - 1280.0).abs() <= 1.0, "{clock:?}");
        // Справа — то же, с половиной от 18; соседи — вплотную.
        let keyboard = place(&mut ui, "keyboard");
        assert_eq!(keyboard.x1, 2560.0 - 10.0 - 15.0 + 9.0);
        assert_eq!(place(&mut ui, "cpu").x1, keyboard.x0);
    }

    #[test]
    fn solid_bar_is_edge_to_edge() {
        let solid = bar("style = \"solid\"\n");
        assert_eq!(solid.config.plate(), (0.0, 40.0));
        let mut ui = filled(&solid, &[("keyboard", "EN")]);
        let (sigil, keyboard) = (place(&mut ui, "sigil"), place(&mut ui, "keyboard"));
        assert_eq!((sigil.x0, sigil.y0, sigil.y1), (6.0, 0.0, 40.0));
        assert_eq!(keyboard.x1, 2560.0 - 14.0 + 9.0);
    }

    #[test]
    fn rules_show_up_between_groups_that_have_something() {
        let bar = bar("left = [\"sigil\", \"|\", \"mode\", \"|\", \"title\"]\n");
        let mut ui = filled(&bar, &[("title", "cargo build")]);
        let shown = |ui: &mut Ui, n: usize| {
            let id = Config::rule_id(0, n);
            // Уже такой — `show` ничего не меняет.
            !ui.get_mut::<Rule>(&id).unwrap().show(true)
        };
        assert!(!shown(&mut ui, 1), "режима нет — и черты перед ним");
        assert!(shown(&mut ui, 3));
        let sigil = place(&mut ui, "sigil");
        let title = place(&mut ui, "title");
        assert_eq!(title.x0, sigil.x1 + 17.0, "черта с полями");
    }

    #[test]
    fn new_keys_parse() {
        let c = bar("").config;
        assert_eq!(c.style, Style::Islands);
        assert_eq!(c.plate(), (6.0, 34.0));
        assert_eq!(c.gap, [16.0, 16.0, 18.0]);
        assert!(c.line.enabled && c.labels);
        assert_eq!(c.label("сеть"), Some("сеть"));
        assert_eq!(c.label(""), None);
        let c = bar("labels = false\nheight = 20\n[line]\nenabled = false\n").config;
        assert_eq!(c.label("сеть"), None, "подписи выключены у всех");
        assert!(!c.line.enabled);
        assert_eq!(c.plate(), (0.0, 20.0), "плашка не выше панели");
        let wrong = BUILTIN.replace("\"islands\"", "\"остров\"");
        assert!(toml::from_str::<Config>(&wrong).is_err());
    }

    #[test]
    #[cfg(all(
        feature = "bar-cards",
        feature = "bar-audio",
        feature = "bar-battery",
        feature = "bar-network",
        feature = "bar-clock"
    ))]
    fn cards_can_be_off_and_a_command_wins() {
        const WITH_CARDS: [&str; 4] = ["audio", "network", "battery", "clock"];
        let cards = |user: &str| {
            let c = bar(user).config;
            WITH_CARDS.map(|m| c.card(m))
        };
        assert_eq!(cards(""), [true; 4]);
        assert_eq!(cards("[cards]\nenabled = false\n"), [false; 4]);
        assert_eq!(cards("[audio]\ncard = false\n"), [false, true, true, true]);
        assert_eq!(
            cards("[clock]\non-click = \"foot cal\"\n"),
            [true, true, true, false],
            "своя команда сильнее"
        );
        let c = bar("").config;
        assert!(!c.card("cpu") && !c.card("sigil") && !c.card("нет такого"));
        assert_eq!(c.cards.interval, 1.0);
    }

    #[test]
    fn modules_with_a_command_can_be_clicked() {
        use mercurius::widget::Input;
        let clicks = |user: &str| {
            let mut ui = filled(&bar(user), &[("cpu", "4%")]);
            let at = place(&mut ui, "cpu").center();
            let now = Duration::ZERO;
            ui.pointer(Input::Enter(at), now);
            ui.pointer(Input::Press(at), now);
            ui.pointer(Input::Release(at), now).len()
        };
        assert_eq!(clicks(""), 0, "по процессору щёлкать незачем");
        assert_eq!(clicks("[cpu]\non-click = \"foot htop\"\n"), 1);
    }

    #[test]
    fn long_text_is_cut() {
        assert_eq!(shorten("заголовок", 0), "заголовок");
        assert_eq!(shorten("заголовок", 9), "заголовок");
        assert_eq!(shorten("новый заголовок", 7), "новый…");
    }

    #[cfg(feature = "bar-media")]
    #[test]
    fn media_text_joins_and_cuts() {
        let now = |title: &str, artist: &str| media::Now {
            title: title.into(),
            artist: artist.into(),
            playing: true,
            ..media::Now::default()
        };
        assert_eq!(media_text(&now("Песня", "Группа"), 0), "Группа — Песня");
        assert_eq!(media_text(&now("Песня", ""), 0), "Песня");
        assert_eq!(media_text(&now("", "Группа"), 0), "Группа");
        assert_eq!(media_text(&now("", ""), 10), "");
        // Влезает ровно — не режем.
        assert_eq!(media_text(&now("abcdefghij", ""), 10), "abcdefghij");
        assert_eq!(media_text(&now("abcdefghijk", ""), 10), "abcdefghi…");
        // Считаем символы, а не байты; пробел перед «…» не оставляем.
        assert_eq!(media_text(&now("Привет мир большой", ""), 8), "Привет…");
    }

    #[test]
    fn short_names() {
        let mut names = HashMap::new();
        assert_eq!(short_layout("English (US)", &names), "EN");
        assert_eq!(short_layout("Russian", &names), "RU");
        assert_eq!(short_layout("Esperanto", &names), "ES");
        names.insert("Russian".into(), "РУ".into());
        assert_eq!(short_layout("Russian", &names), "РУ");
        assert_eq!(short_app("org.gnome.Nautilus"), "nautilus");
        assert_eq!(short_app("firefox"), "firefox");
        assert_eq!(short_app("org.telegram.desktop"), "telegram");
    }

    #[test]
    fn title_follows_last_focus_on_shown_desk() {
        let mut w = World::default();
        w.apply(Event::Monitors(vec![alchemist::Monitor {
            name: "DP-1".into(),
            focused: true,
            workspace: 1,
            overlay: None,
        }]));
        let win = alchemist::Window {
            id: 7,
            title: Some("t".into()),
            monitor: Some("DP-1".into()),
            workspace: Some(1),
            ..Default::default()
        };
        w.apply(Event::Windows(vec![win.clone()]));
        w.apply(Event::Focus(Some(win)));
        assert_eq!(w.title("DP-1").map(|w| w.id), Some(7));
        // Перешли на пустой стол: заголовка нет.
        w.apply(Event::Focus(None));
        assert!(w.title("DP-1").is_none());
    }
}
