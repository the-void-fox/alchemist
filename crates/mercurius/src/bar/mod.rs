//! Панель: по одной на монитор, три части ряда одной ширины. Состояние
//! столов, окон, режима и раскладки приходит от Alchemist по IPC, система
//! (процессор, память, сеть, звук, заряд) — из опроса в своём потоке, часы
//! тикают по таймеру ровно на границе минуты.
//!
//! Модули — плагины: cargo-фича `bar-…` и место в `left`/`center`/`right`
//! в `bar.toml`.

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
        feature = "bar-system"
    )),
    allow(dead_code, unused_imports, unused_variables)
)]

mod cell;
mod sys;
#[cfg(feature = "bar-workspaces")]
mod workspaces;

use std::{collections::HashMap, path::PathBuf, sync::mpsc::Sender as StdSender, time::Duration};

use anyhow::{Result, bail};
use mercurius::{
    config::Layers,
    layout::{Align, Group},
    shell::{Button, LayerSpec, Program, Shell, Spec, SurfaceId, run},
    theme::ThemeSource,
    ui::{Frame, Ui},
    widget::Response,
};
use serde::Deserialize;
use serde_json::json;
use tracing::{info, warn};
use vello_cpu::kurbo::Point;

use self::{
    cell::{Cell, Ink},
    sys::{Polled, Snapshot},
};
use crate::{
    alchemist::{self, Event},
    clock,
};

const BUILTIN: &str = include_str!("../../bar.toml");

const CONFIG: u64 = 1;
const CLOCK: u64 = 1 << 32;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    height: u32,
    position: Position,
    outputs: Vec<String>,
    interval: f64,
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
    cpu: Plain,
    memory: Plain,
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
    label: String,
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct ClockConfig {
    seconds: bool,
    date: bool,
    planet: bool,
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
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct BatteryConfig {
    label: String,
    warn: u32,
    on_click: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct NetworkConfig {
    label: String,
    speed: bool,
    on_click: String,
}

impl Config {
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
            "cpu" => &self.cpu.on_click,
            "memory" => &self.memory.on_click,
            _ => "",
        }
    }
}

/// Модуль собран (его фича включена)?
// Со всеми фичами ветки сливаются в `true`, но наборы фич бывают разные.
#[allow(clippy::match_like_matches_macro)]
fn built(module: &str) -> bool {
    match module {
        "sigil" | "mode" => true,
        "workspaces" => cfg!(feature = "bar-workspaces"),
        "title" => cfg!(feature = "bar-title"),
        "clock" => cfg!(feature = "bar-clock"),
        "keyboard" => cfg!(feature = "bar-keyboard"),
        "audio" => cfg!(feature = "bar-audio"),
        "battery" => cfg!(feature = "bar-battery"),
        "network" => cfg!(feature = "bar-network"),
        "cpu" | "memory" => cfg!(feature = "bar-system"),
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
    let bar = Bar {
        config,
        layers,
        panels: Vec::new(),
        world: World::default(),
        sys: Snapshot::default(),
        poke: None,
        long_date: false,
        subscribed: false,
        ticks: 0,
    };
    run(bar, theme, Some(source))
}

impl Bar {
    fn start_poll(&mut self, shell: &Shell) {
        let c = &self.config;
        let want = sys::Want {
            cpu: c.uses("cpu") && built("cpu"),
            memory: c.uses("memory") && built("memory"),
            network: c.uses("network") && built("network"),
            battery: c.uses("battery") && built("battery"),
            audio: c.uses("audio") && built("audio"),
        };
        // Старый поток кончится сам, когда отпустим его отправитель.
        self.poke = None;
        if want.cpu || want.memory || want.network || want.battery || want.audio {
            let interval = Duration::from_secs_f64(c.interval.clamp(0.25, 60.0));
            self.poke = Some(sys::start(shell.sender(), want, interval));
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

    /// Панели — ровно на тех мониторах, где должны быть.
    fn sync_panels(&mut self, shell: &mut Shell) {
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
        for output in outputs {
            if self.panels.iter().any(|p| p.output == output) {
                continue;
            }
            let ui = self.build(shell);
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
    }

    fn close_all(&mut self, shell: &mut Shell) {
        for p in self.panels.drain(..) {
            shell.close(p.id);
        }
    }

    fn build(&self, shell: &Shell) -> Ui {
        let frame = match self.config.position {
            Position::Top => Frame::Bottom,
            Position::Bottom => Frame::Top,
        };
        let mut ui = Ui::new(shell.theme().clone(), "Панель")
            .root(Group::row().inset(10.0, 0.0).gap(0.0))
            .frame_edge(frame);
        let row = || Group::row().share().gap(2.0).align(Align::Center);
        ui.group(row(), |ui| {
            for m in &self.config.left {
                self.module(ui, m);
            }
        });
        ui.group(row(), |ui| {
            ui.spacer();
            for m in &self.config.center {
                self.module(ui, m);
            }
            ui.spacer();
        });
        ui.group(row(), |ui| {
            ui.spacer();
            for m in &self.config.right {
                self.module(ui, m);
            }
        });
        ui
    }

    fn module(&self, ui: &mut Ui, name: &str) {
        if !built(name) {
            warn!("панель: модуля «{name}» нет (не собран или неизвестен)");
            return;
        }
        let c = &self.config;
        let label = |cell: Cell, label: &str| {
            if label.is_empty() {
                cell
            } else {
                cell.label(label)
            }
        };
        match name {
            "sigil" => {
                ui.push(Cell::new("sigil").glyph(&c.sigil.glyph).clickable());
            }
            #[cfg(feature = "bar-workspaces")]
            "workspaces" => {
                ui.push(workspaces::Workspaces::new(
                    "workspaces",
                    c.workspaces.style,
                ));
            }
            "mode" => {
                ui.push(label(Cell::new("mode"), &c.mode.label));
            }
            "title" => {
                ui.push(label(Cell::new("title").plain().grow(), &c.title.label));
            }
            "clock" => {
                let reserve = if c.clock.seconds { "00:00:00" } else { "00:00" };
                ui.push(label(
                    Cell::new("clock").clickable().reserve(reserve),
                    &c.clock.label,
                ));
            }
            "keyboard" => {
                ui.push(label(Cell::new("keyboard").clickable(), &c.keyboard.label));
            }
            "audio" => {
                ui.push(label(
                    Cell::new("audio").clickable().reserve("100%"),
                    &c.audio.label,
                ));
            }
            "battery" => {
                ui.push(label(
                    Cell::new("battery").reserve("100%"),
                    &c.battery.label,
                ));
            }
            "network" => {
                let reserve = if c.network.speed {
                    "↓000K ↑000K"
                } else {
                    ""
                };
                ui.push(label(
                    Cell::new("network").reserve(reserve),
                    &c.network.label,
                ));
            }
            "cpu" => {
                ui.push(label(Cell::new("cpu").reserve("100%"), &c.cpu.label));
            }
            "memory" => {
                ui.push(label(Cell::new("memory").reserve("100%"), &c.memory.label));
            }
            _ => {}
        }
    }

    /// Обновить все панели по тому, что известно.
    fn refresh(&mut self, shell: &mut Shell) {
        let now = shell.now();
        let time = clock::now();
        let c = &self.config;
        let w = &self.world;
        let s = &self.sys;
        #[cfg(feature = "bar-workspaces")]
        let motion = shell.theme().motion("workspaces", "move", "workspaces");
        for p in &self.panels {
            let Some(ui) = shell.ui(p.id) else { continue };
            let monitor = w.monitors.iter().find(|m| m.name == p.output);
            let mut set = |id: &str, value: String, ink: Ink| {
                if let Some(cell) = ui.get_mut::<Cell>(id) {
                    cell.set(value, ink);
                }
            };
            // Режим клавиш.
            set("mode", w.mode.clone().unwrap_or_default(), Ink::Signal);
            // Заголовок.
            let window = w.title(&p.output);
            set(
                "title",
                window.and_then(|w| w.title.clone()).unwrap_or_default(),
                Ink::Muted,
            );
            // Раскладка.
            let layout = w.keyboard.as_ref().and_then(|k| {
                let name = k.layouts.get(k.active)?;
                (k.layouts.len() > 1).then(|| short_layout(name, &c.keyboard.names))
            });
            set("keyboard", layout.unwrap_or_default(), Ink::Full);
            // Часы.
            set("clock", time.clock(c.clock.seconds), Ink::Full);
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
                Some(a) => set("audio", format!("{}%", a.percent), Ink::Full),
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
            // Подписи, которые зависят от состояния.
            if let Some(cell) = ui.get_mut::<Cell>("title") {
                let app = window
                    .filter(|_| c.title.app)
                    .and_then(|w| w.app_id.as_deref())
                    .map(short_app);
                let label = app
                    .as_deref()
                    .or((!c.title.label.is_empty()).then_some(c.title.label.as_str()));
                cell.set_label(label);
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
                    (!c.clock.label.is_empty()).then(|| c.clock.label.clone())
                };
                cell.set_label(label.as_deref());
                cell.set_glyph(c.clock.planet.then(|| clock::planet(time.weekday)));
            }
            if let Some(cell) = ui.get_mut::<Cell>("network") {
                let label = match &s.network {
                    Some(n) if n.wireless && c.network.label == "сеть" => "wi-fi",
                    _ => c.network.label.as_str(),
                };
                cell.set_label((!label.is_empty()).then_some(label));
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
                ws.set(desks, monitor.is_some_and(|m| m.focused), now, &motion);
            }
            let _ = monitor;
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

    fn wpctl(&self, args: &[&str]) {
        let status = std::process::Command::new("wpctl").args(args).status();
        if let Err(e) = status {
            warn!("wpctl: {e}");
        }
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

/// «English (US)» → EN, «Russian» → RU; свои имена — из настроек.
fn short_layout(name: &str, names: &HashMap<String, String>) -> String {
    if let Some(short) = names.get(name) {
        return short.clone();
    }
    let known = [
        ("English", "EN"),
        ("Russian", "RU"),
        ("Ukrainian", "UA"),
        ("Belarusian", "BY"),
        ("Kazakh", "KZ"),
        ("German", "DE"),
        ("French", "FR"),
        ("Spanish", "ES"),
        ("Italian", "IT"),
        ("Polish", "PL"),
        ("Czech", "CZ"),
        ("Japanese", "JA"),
        ("Georgian", "KA"),
        ("Armenian", "HY"),
    ];
    if let Some((_, short)) = known.iter().find(|(full, _)| name.starts_with(full)) {
        return (*short).into();
    }
    name.chars()
        .filter(|c| c.is_alphabetic())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect()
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
        self.start_poll(shell);
        self.tick(shell);
        self.sync_panels(shell);
    }

    fn outputs_changed(&mut self, shell: &mut Shell) {
        self.sync_panels(shell);
    }

    fn closed(&mut self, shell: &mut Shell, surface: SurfaceId) {
        shell.close(surface);
        self.panels.retain(|p| p.id != surface);
    }

    fn response(&mut self, shell: &mut Shell, surface: SurfaceId, id: &str, response: Response) {
        let Some(output) = self.output_of(surface) else {
            return;
        };
        let command = self.config.on_click(id);
        if matches!(response, Response::Clicked | Response::Selected(_)) && !command.is_empty() {
            alchemist::spawn(&["sh".into(), "-c".into(), command.into()]);
            return;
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
            ("audio", Response::Clicked) => {
                self.wpctl(&["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]);
            }
            ("audio", Response::Changed(steps)) => {
                let step = self.config.audio.step.clamp(1, 50);
                let limit = format!("{:.2}", f64::from(self.config.audio.max) / 100.0);
                let change = if steps < 0.0 {
                    format!("{step}%+")
                } else {
                    format!("{step}%-")
                };
                self.wpctl(&["set-volume", "-l", &limit, "@DEFAULT_AUDIO_SINK@", &change]);
            }
            ("clock", Response::Clicked) => {
                self.long_date = !self.long_date;
                self.refresh(shell);
            }
            _ => {}
        }
    }

    fn click(&mut self, _: &mut Shell, _: SurfaceId, _: Point, _: Button) {}

    fn timer(&mut self, shell: &mut Shell, token: u64) {
        if token == CLOCK | self.ticks {
            self.refresh(shell);
            self.tick(shell);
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
        if let Ok(polled) = message.downcast::<Polled>() {
            self.sys = polled.0;
            self.refresh(shell);
        }
    }

    fn watched(&mut self, shell: &mut Shell, token: u64) {
        if token != CONFIG {
            return;
        }
        match self.layers.load::<Config>() {
            Ok(config) => {
                info!("панель: настройки перечитаны");
                self.config = config;
                self.close_all(shell);
                if !self.subscribed {
                    alchemist::subscribe(shell.sender(), FromAlchemist);
                    self.subscribed = true;
                }
                self.start_poll(shell);
                self.tick(shell);
                self.sync_panels(shell);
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
                    "sigil"
                        | "workspaces"
                        | "mode"
                        | "title"
                        | "clock"
                        | "keyboard"
                        | "audio"
                        | "battery"
                        | "network"
                        | "cpu"
                        | "memory"
                ),
                "{m}"
            );
        }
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
