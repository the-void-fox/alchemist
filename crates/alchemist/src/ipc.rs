//! IPC: сокет для скриптов и панели, `alchemist msg`.
//!
//! Сокет — `$XDG_RUNTIME_DIR/alchemist.<WAYLAND_DISPLAY>.sock`, путь — в
//! `ALCHEMIST_SOCKET` у программ сеанса. Разговор — строками JSON: запрос в
//! строке, ответ в строке, `{"ok": …}` или `{"error": "…"}`.
//!
//! ```text
//! "windows"   "workspaces"   "monitors"   "focus"
//! {"action": "workspace 3"}             то же, что в [binds]
//! {"focus-window": 5}   {"close-window": 5}
//! {"focus-workspace": {"monitor": "DP-3", "number": 2}}
//! "keyboard"  раскладки клавиатуры и какая включена
//! "plugins"   плагины: собран ли, включён ли, что делает
//! "outputs"   мониторы для настроек: режимы, масштаб, место, конфиг
//! "input"     ручки `[input]`, тем же видом, что у плагинов
//! "animations" слои анимаций: что в коде, в конфиге и что вышло
//! "events"    поток: сразу всё состояние, дальше — что изменилось
//! {"pointer": {"move": {"x": 100, "y": 20}}}   {"pointer": {"click": "left"}}
//! {"key": ["ctrl+v", "Return"]}   {"type": "hello"}
//!             мышь и клавиатура — только с `[ipc] input = true`
//! ```
//!
//! Каждый клиент — в своём потоке; в цикл композитора приходят только
//! готовые запросы. Подписчик, который не читает события, отключается, а не
//! копит их в памяти и не тормозит композитор.

use std::{
    env,
    ffi::OsStr,
    io::{BufRead, BufReader, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, SyncSender, TrySendError},
    },
};

use alchemist_api::{Knob, Plugin, Settings, WindowId};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use smithay::reexports::calloop::{
    LoopHandle,
    channel::{self, Event as ChannelEvent},
};
use tracing::{debug, info, warn};

use crate::{
    animation::{self, AnimationConfig, Curve, MotionConfig, Slide},
    binds,
    output_states::OutputState,
    state::Alchemist,
    workspace::Cover,
};

/// Переменная окружения с путём к сокету.
pub const SOCKET_VAR: &str = "ALCHEMIST_SOCKET";
/// Сколько событий подписчик может не прочитать, прежде чем его отключат.
const BACKLOG: usize = 256;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum Request {
    /// Действие, как в [binds]: «workspace 3», «spawn foot», «focus left».
    Action(String),
    FocusWindow(u64),
    CloseWindow(u64),
    /// Стол на этом мониторе, с 1. Панели на каждом мониторе — свой.
    FocusWorkspace {
        monitor: String,
        number: usize,
    },
    Monitors,
    Outputs,
    Workspaces,
    Windows,
    Focus,
    /// Режим клавиш: имя из `[modes]` или null — обычные сочетания.
    Mode,
    /// Раскладки клавиатуры и какая включена.
    Keyboard,
    /// Плагины: собранные и нет, какие включены в `plugins`.
    Plugins,
    /// Ручки таблицы `[input]`.
    Input,
    /// Виды анимаций и их слои.
    Animations,
    Events,
    /// Мышь, как от устройства: для автоматических проверок. Только с
    /// `[ipc] input = true`.
    Pointer(Pointer),
    /// Нажать сочетания по очереди: «Tab», «ctrl+shift+Tab». Только с
    /// `[ipc] input = true`.
    Key(Vec<String>),
    /// Зажать сочетание (`down`) или отпустить: перетащить окно с Mod.
    /// Только с `[ipc] input = true`.
    Hold {
        combo: String,
        down: bool,
    },
    /// Напечатать текст клавишами текущей раскладки. Только с
    /// `[ipc] input = true`.
    Type(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub enum Pointer {
    /// Курсор — в точку общего пространства мониторов (x, y из monitors).
    Move {
        x: f64,
        y: f64,
    },
    Press(MouseButton),
    Release(MouseButton),
    /// Нажать и отпустить.
    Click(MouseButton),
    /// Колесо, в шагах; вниз — больше нуля.
    Scroll(f64),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

impl MouseButton {
    /// Код кнопки (linux/input-event-codes.h).
    #[cfg_attr(not(feature = "script-input"), allow(dead_code))]
    pub fn code(self) -> u32 {
        match self {
            Self::Left => 0x110,
            Self::Right => 0x111,
            Self::Middle => 0x112,
        }
    }
}

/// Таблица `[ipc]` конфига.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct IpcConfig {
    /// Открыть сокет.
    pub enabled: bool,
    /// Разрешить запросы `pointer`, `key` и `type`: скрипт водит мышью и
    /// печатает.
    pub input: bool,
}

impl Default for IpcConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            input: false,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reply {
    Ok(Value),
    Error(String),
}

/// Плагин для `alchemist msg plugins` и раздела «Плагины» в настройках.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PluginState {
    pub name: String,
    /// Что делает, одной строкой. У несобранного — пусто: его описания в
    /// бинаре нет.
    pub about: String,
    /// Вошёл в сборку (cargo-фича с его именем).
    pub built: bool,
    /// Загружен: собран и есть в `plugins` (или `plugins` не задан).
    pub enabled: bool,
    /// Даёт макет столов.
    pub layout: bool,
    /// Даёт дополнение: действия, события, свой вид.
    pub extension: bool,
    /// Действия для `[binds]`.
    pub actions: Vec<String>,
    /// Ручки (`alchemist_api::Knob`): описание, `default` — что в плагине,
    /// `config` — что задано в файлах конфига, без Соли.
    #[serde(default)]
    pub knobs: Vec<Value>,
}

/// Анимации для `alchemist msg animations` и раздела «Анимации» в
/// настройках.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct AnimationStates {
    /// Куда уезжает стол: сейчас и без Соли.
    pub workspace_slide: Slide,
    pub config_slide: Slide,
    /// `default`, за ним — виды.
    pub layers: Vec<AnimationLayer>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnimationLayer {
    /// Имя слоя в `[animations]`.
    pub name: String,
    pub about: String,
    /// Что в коде, пока слои молчат.
    pub base: MotionConfig,
    /// Этот слой в файлах конфига, без Соли: только то, что задано.
    pub config: MotionConfig,
    /// Что вышло из всех слоёв.
    pub now: MotionConfig,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MonitorState {
    pub name: String,
    pub focused: bool,
    /// Стол на экране, с 1.
    pub workspace: usize,
    /// Стол поверх него (спецстол): имя.
    #[serde(default)]
    pub overlay: Option<String>,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceState {
    pub monitor: String,
    /// С 1, свой у каждого монитора.
    pub number: usize,
    pub layout: String,
    pub windows: usize,
    /// Показан на своём мониторе.
    pub shown: bool,
    /// Показан, и монитор в фокусе.
    pub focused: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub id: u64,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub monitor: Option<String>,
    pub workspace: Option<usize>,
    pub floating: bool,
    /// Метки от дополнений: `pin` — на всех столах своего монитора.
    #[serde(default)]
    pub marks: Vec<String>,
    /// Имя стола, если он с именем (спецстол); номера `workspace` тогда нет.
    #[serde(default)]
    pub workspace_name: Option<String>,
    pub fullscreen: bool,
    pub maximized: bool,
    /// Где окно и какого размера на самом деле: x, y, ширина, высота в
    /// общих координатах. Есть только в ответе на `windows` и только у
    /// показанных окон: в поток событий не попадает, иначе каждое движение
    /// окна было бы событием.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<[i32; 4]>,
}

/// Раскладки клавиатуры, как их называет xkb («English (US)», «Russian»).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeyboardState {
    pub layouts: Vec<String>,
    /// Какая включена, с нуля.
    pub active: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
enum Event<'a> {
    Monitors(&'a [MonitorState]),
    Workspaces(&'a [WorkspaceState]),
    Windows(&'a [WindowState]),
    Focus(Option<&'a WindowState>),
    Mode(Option<&'a str>),
    Keyboard(&'a KeyboardState),
}

impl Event<'_> {
    fn line(&self) -> Arc<str> {
        let mut line = serde_json::to_string(self).expect("события сериализуются всегда");
        line.push('\n');
        line.into()
    }
}

enum Message {
    Request(Request, mpsc::Sender<Reply>),
    Subscribe(SyncSender<Arc<str>>),
}

/// Что подписчики уже получили: шлём только изменения.
#[derive(Default)]
struct Sent {
    monitors: Vec<MonitorState>,
    workspaces: Vec<WorkspaceState>,
    /// Окна без заголовков: дёшево сравнивать на каждом витке.
    layout: Vec<(u64, Option<usize>, bool, Option<Cover>)>,
    windows: Vec<WindowState>,
    focus: Option<WindowState>,
    mode: Option<String>,
    keyboard: KeyboardState,
}

pub struct Ipc {
    path: PathBuf,
    subscribers: Vec<SyncSender<Arc<str>>>,
    sent: Sent,
    /// Окно сменило заголовок или app_id.
    titles_changed: bool,
    /// Можно ли скриптам водить мышью и печатать.
    input: bool,
}

impl Ipc {
    /// Открыть сокет. Не вышло — Alchemist работает и без него.
    pub fn start(
        socket_name: &OsStr,
        handle: &LoopHandle<'static, Alchemist>,
        config: &IpcConfig,
    ) -> Option<Self> {
        if !config.enabled {
            info!("IPC выключен: [ipc] enabled = false");
            return None;
        }
        match Self::bind(socket_name, handle) {
            Ok(mut ipc) => {
                ipc.input = config.input;
                Some(ipc)
            }
            Err(e) => {
                warn!("IPC: {e:#}");
                None
            }
        }
    }

    fn bind(socket_name: &OsStr, handle: &LoopHandle<'static, Alchemist>) -> Result<Self> {
        let dir = env::var_os("XDG_RUNTIME_DIR").context("нет XDG_RUNTIME_DIR")?;
        let mut name = OsStr::new("alchemist.").to_owned();
        name.push(socket_name);
        name.push(".sock");
        let path = PathBuf::from(dir).join(name);
        // Имя дисплея наше, значит и сокет с ним — от нашего прошлого запуска.
        let _ = std::fs::remove_file(&path);
        let listener =
            UnixListener::bind(&path).with_context(|| format!("сокет {}", path.display()))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;

        let (sender, channel) = channel::channel::<Message>();
        handle
            .insert_source(channel, |event, _, state| {
                if let ChannelEvent::Msg(message) = event {
                    state.ipc_message(message);
                }
            })
            .map_err(|e| anyhow::anyhow!("цикл событий: {e}"))?;
        std::thread::Builder::new()
            .name("ipc".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let sender = sender.clone();
                    let _ = std::thread::Builder::new()
                        .name("ipc-client".into())
                        .spawn(move || serve(stream, sender));
                }
            })?;
        info!("IPC: {}", path.display());
        Ok(Self {
            path,
            subscribers: Vec::new(),
            sent: Sent::default(),
            titles_changed: false,
            input: false,
        })
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    fn broadcast(&mut self, event: Event) {
        let line = event.line();
        self.subscribers
            .retain(|tx| match tx.try_send(line.clone()) {
                Ok(()) => true,
                Err(TrySendError::Full(_)) => {
                    debug!("IPC: подписчик не читает события — отключаем");
                    false
                }
                Err(TrySendError::Disconnected(_)) => false,
            });
    }
}

impl Drop for Ipc {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Один клиент: читает запросы строками, ждёт ответа композитора.
fn serve(stream: UnixStream, sender: channel::Sender<Message>) {
    let Ok(read) = stream.try_clone() else {
        return;
    };
    let mut write = stream;
    for line in BufReader::new(read).lines() {
        let Ok(line) = line else { return };
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Request>(&line) {
            Ok(Request::Events) => {
                let (tx, rx) = mpsc::sync_channel(BACKLOG);
                if sender.send(Message::Subscribe(tx)).is_err() {
                    return;
                }
                for event in rx {
                    if write.write_all(event.as_bytes()).is_err() {
                        return;
                    }
                }
                return;
            }
            Ok(request) => {
                let (tx, rx) = mpsc::channel();
                if sender.send(Message::Request(request, tx)).is_err() {
                    return;
                }
                match rx.recv() {
                    Ok(reply) => reply,
                    Err(_) => return,
                }
            }
            Err(e) => Reply::Error(format!("непонятный запрос: {e}")),
        };
        let mut line = serde_json::to_string(&reply).expect("ответ сериализуется всегда");
        line.push('\n');
        if write.write_all(line.as_bytes()).is_err() {
            return;
        }
    }
}

impl Alchemist {
    fn ipc_message(&mut self, message: Message) {
        match message {
            Message::Request(request, reply) => {
                let answer = match self.ipc_request(request) {
                    Ok(value) => Reply::Ok(value),
                    Err(e) => Reply::Error(format!("{e:#}")),
                };
                let _ = reply.send(answer);
            }
            Message::Subscribe(tx) => {
                // Старым подписчикам — то, что изменилось до этой минуты;
                // новому — всё состояние целиком.
                self.ipc_events();
                let monitors = self.monitor_states();
                let workspaces = self.workspace_states();
                let layout = self.window_layout();
                let windows = self.window_states();
                let focus = self.focus_state(&windows);
                let keyboard = self.keyboard_state();
                let lines = [
                    Event::Monitors(&monitors).line(),
                    Event::Workspaces(&workspaces).line(),
                    Event::Windows(&windows).line(),
                    Event::Focus(focus.as_ref()).line(),
                    Event::Mode(self.mode.as_deref()).line(),
                    Event::Keyboard(&keyboard).line(),
                ];
                let Some(ipc) = &mut self.ipc else { return };
                if lines.into_iter().all(|line| tx.try_send(line).is_ok()) {
                    ipc.subscribers.push(tx);
                }
                ipc.titles_changed = false;
                ipc.sent = Sent {
                    monitors,
                    workspaces,
                    layout,
                    windows,
                    focus,
                    mode: self.mode.clone(),
                    keyboard,
                };
            }
        }
    }

    fn ipc_request(&mut self, request: Request) -> Result<Value> {
        let value = match request {
            Request::Action(action) => {
                let action = binds::action(&action, &self.registry)?;
                self.run(action);
                Value::Null
            }
            Request::FocusWindow(id) => {
                let id = WindowId(id);
                if !self.windows.contains_key(&id) {
                    bail!("окна {} нет", id.0);
                }
                self.activate_window(id);
                Value::Null
            }
            Request::CloseWindow(id) => {
                let toplevel = self.windows.get(&WindowId(id)).and_then(|w| w.toplevel());
                let Some(toplevel) = toplevel else {
                    bail!("окна {id} нет");
                };
                toplevel.send_close();
                Value::Null
            }
            Request::FocusWorkspace { monitor, number } => {
                self.show_workspace_on(&monitor, number)?;
                Value::Null
            }
            Request::Monitors => serde_json::to_value(self.monitor_states())?,
            Request::Outputs => serde_json::to_value(self.output_states())?,
            Request::Workspaces => serde_json::to_value(self.workspace_states())?,
            Request::Windows => {
                let mut windows = self.window_states();
                for w in &mut windows {
                    w.geometry = self
                        .windows
                        .get(&WindowId(w.id))
                        .and_then(|window| self.window_geometry(window))
                        .map(|g| [g.loc.x, g.loc.y, g.size.w, g.size.h]);
                }
                serde_json::to_value(windows)?
            }
            Request::Focus => serde_json::to_value(self.focus_state(&self.window_states()))?,
            Request::Mode => serde_json::to_value(&self.mode)?,
            Request::Keyboard => serde_json::to_value(self.keyboard_state())?,
            Request::Plugins => serde_json::to_value(self.plugin_states())?,
            Request::Input => serde_json::to_value(self.input_states())?,
            Request::Animations => serde_json::to_value(self.animation_states())?,
            Request::Events => bail!("events — только первым запросом в соединении"),
            #[cfg(not(feature = "script-input"))]
            Request::Pointer(_) | Request::Key(_) | Request::Hold { .. } | Request::Type(_) => {
                bail!("Alchemist собран без ввода из скриптов (cargo-фича script-input)");
            }
            #[cfg(feature = "script-input")]
            Request::Pointer(_) | Request::Key(_) | Request::Hold { .. } | Request::Type(_)
                if !self.ipc.as_ref().is_some_and(|ipc| ipc.input) =>
            {
                bail!("мышь и клавиатура по IPC выключены; включает их [ipc] input = true");
            }
            #[cfg(feature = "script-input")]
            request @ (Request::Pointer(_)
            | Request::Key(_)
            | Request::Hold { .. }
            | Request::Type(_)) => {
                self.script_input(request)?;
                Value::Null
            }
        };
        Ok(value)
    }

    /// Окно сменило заголовок или app_id: подписчикам — новый список окон.
    pub fn ipc_titles_changed(&mut self) {
        if let Some(ipc) = &mut self.ipc {
            ipc.titles_changed = true;
        }
    }

    /// После каждого витка цикла: разослать подписчикам, что изменилось.
    /// Без подписчиков — ничего не считает. Заголовки окон читаются, только
    /// когда окна сдвинулись или какой-то заголовок сменился.
    pub fn ipc_events(&mut self) {
        let Some(ipc) = &self.ipc else { return };
        if ipc.subscribers.is_empty() {
            return;
        }
        let monitors = self.monitor_states();
        let workspaces = self.workspace_states();
        let layout = self.window_layout();
        let windows =
            (layout != ipc.sent.layout || ipc.titles_changed).then(|| self.window_states());
        let focus = self.focus_state(windows.as_deref().unwrap_or(&ipc.sent.windows));
        let keyboard = self.keyboard_state();

        let ipc = self.ipc.as_mut().expect("проверено выше");
        if monitors != ipc.sent.monitors {
            ipc.broadcast(Event::Monitors(&monitors));
            ipc.sent.monitors = monitors;
        }
        if workspaces != ipc.sent.workspaces {
            ipc.broadcast(Event::Workspaces(&workspaces));
            ipc.sent.workspaces = workspaces;
        }
        ipc.sent.layout = layout;
        ipc.titles_changed = false;
        if let Some(windows) = windows
            && windows != ipc.sent.windows
        {
            ipc.broadcast(Event::Windows(&windows));
            ipc.sent.windows = windows;
        }
        if focus != ipc.sent.focus {
            ipc.broadcast(Event::Focus(focus.as_ref()));
            ipc.sent.focus = focus;
        }
        if self.mode != ipc.sent.mode {
            ipc.broadcast(Event::Mode(self.mode.as_deref()));
            ipc.sent.mode = self.mode.clone();
        }
        if keyboard != ipc.sent.keyboard {
            ipc.broadcast(Event::Keyboard(&keyboard));
            ipc.sent.keyboard = keyboard;
        }
    }

    fn plugin_states(&self) -> Vec<PluginState> {
        let enabled = self.registry.plugins();
        let files = self.config_source.load_files().ok();
        let files = files.map(|(config, _)| config.plugin_settings);
        let built = crate::plugins::built().into_iter().map(|p| PluginState {
            name: p.name().into(),
            about: p.about().into(),
            built: true,
            enabled: enabled.iter().any(|e| e.name() == p.name()),
            layout: p.layout().is_some(),
            extension: p.extension().is_some(),
            actions: p.actions().iter().map(|a| a.to_string()).collect(),
            knobs: knob_states(p, files.as_ref().and_then(|f| f.get(p.name()))),
        });
        let missing = crate::plugins::missing()
            .into_iter()
            .map(|name| PluginState {
                name: name.into(),
                about: String::new(),
                built: false,
                enabled: false,
                layout: false,
                extension: false,
                actions: Vec::new(),
                knobs: Vec::new(),
            });
        built.chain(missing).collect()
    }

    /// `config` — `[input]` из файлов конфига, без Соли.
    fn input_states(&self) -> Vec<Value> {
        let files = self.config_source.load_files().ok();
        let config = files.map(|(config, _)| Settings::of(&config.input));
        knob_values(
            crate::input_knobs::KNOBS,
            &crate::input_knobs::defaults(),
            &config.unwrap_or_default(),
        )
    }

    fn animation_states(&self) -> AnimationStates {
        let now = &self.animator.config;
        // Файл с ошибкой не применён: за конфиг — то, что работает.
        let files = match self.config_source.load_files() {
            Ok((config, _)) => config.animations,
            Err(_) => now.clone(),
        };
        AnimationStates {
            workspace_slide: now.workspace_slide,
            config_slide: files.workspace_slide,
            layers: animation_layers(now, &files),
        }
    }

    fn keyboard_state(&mut self) -> KeyboardState {
        let (layouts, active) = self.keyboard_layouts();
        KeyboardState { layouts, active }
    }

    fn monitor_states(&self) -> Vec<MonitorState> {
        let focused = self.monitors.focused_index();
        self.monitors
            .iter()
            .enumerate()
            .map(|(i, m)| MonitorState {
                name: m.name.clone(),
                focused: focused == Some(i),
                workspace: m.current + 1,
                overlay: m.over().map(|ws| self.workspace_label(ws)),
                x: m.area.x,
                y: m.area.y,
                width: m.area.w,
                height: m.area.h,
            })
            .collect()
    }

    fn workspace_states(&self) -> Vec<WorkspaceState> {
        let focused = self.monitors.focused_index();
        let mut out = Vec::new();
        for (i, monitor) in self.monitors.iter().enumerate() {
            for (n, &ws) in monitor.workspaces.iter().enumerate() {
                let shown = n == monitor.current;
                out.push(WorkspaceState {
                    monitor: monitor.name.clone(),
                    number: n + 1,
                    layout: self.workspaces[ws].layout.clone(),
                    windows: self.workspaces[ws].windows.len(),
                    shown,
                    focused: shown && focused == Some(i),
                });
            }
        }
        out
    }

    /// Где стоят окна, без заголовков. Порядок — столы по порядку, окна в
    /// порядке появления на столе.
    fn window_layout(&self) -> Vec<(u64, Option<usize>, bool, Option<Cover>)> {
        let mut out = Vec::with_capacity(self.windows.len());
        for (index, ws) in self.workspaces.iter().enumerate() {
            for &id in &ws.windows {
                let cover = ws.cover.filter(|(c, _)| *c == id).map(|(_, kind)| kind);
                out.push((id.0, Some(index), ws.is_floating(id), cover));
            }
        }
        out
    }

    fn window_states(&self) -> Vec<WindowState> {
        self.window_layout()
            .into_iter()
            .map(|(id, ws, floating, cover)| {
                let info = self.info(WindowId(id));
                // И скрытый сейчас стол — на своём мониторе. Спецстол без
                // номера, и монитор у него — пока он показан.
                let monitor = ws
                    .and_then(|ws| self.monitors.get(self.monitors.owner(ws)?))
                    .map(|m| {
                        (
                            m.name.clone(),
                            ws.and_then(|ws| m.number_of(ws)).map(|n| n + 1),
                        )
                    });
                let (monitor, workspace) = match monitor {
                    Some((name, number)) => (Some(name), number),
                    None => (None, None),
                };
                WindowState {
                    id,
                    app_id: info.app_id,
                    title: info.title,
                    monitor,
                    workspace,
                    floating,
                    marks: self
                        .marks
                        .get(&WindowId(id))
                        .map(|m| m.iter().cloned().collect())
                        .unwrap_or_default(),
                    workspace_name: ws.and_then(|ws| self.workspaces[ws].name.clone()),
                    fullscreen: cover == Some(Cover::Fullscreen),
                    maximized: cover == Some(Cover::Maximized),
                    geometry: None,
                }
            })
            .collect()
    }

    fn focus_state(&self, windows: &[WindowState]) -> Option<WindowState> {
        self.monitors.focused()?;
        let id = self.workspaces.get(self.active)?.focused?;
        windows.iter().find(|w| w.id == id.0).cloned()
    }
}

// ── Клиент: alchemist msg ───────────────────────────────────────────────

pub const MSG_HELP: &str = "\
alchemist msg [--json] ЗАПРОС — спросить запущенный Alchemist или отдать команду

  windows | workspaces | monitors | focus   что сейчас есть
  outputs            режимы, масштаб и место мониторов
  action ДЕЙСТВИЕ…                          действие, как в [binds]: action workspace 3
  focus-window ID | close-window ID         окно по номеру из windows
  focus-workspace МОНИТОР НОМЕР             стол на этом мониторе
  mode                                      режим клавиш: обычный или из [modes]
  keyboard                                  раскладки клавиатуры и какая включена
  plugins                                   плагины: собран ли, включён ли
  input                                     [input]: что задано в конфиге
  animations                                анимации: длительность и кривая
  events                                    поток событий, строками JSON
  pointer move X Y | pointer scroll ШАГИ    мышь, как от устройства; только с
  pointer press|release|click [КНОПКА]      [ipc] input = true; КНОПКА —
                                            left (по умолчанию), right, middle
  key СОЧЕТАНИЕ…                            клавиши по очереди: key ctrl+v Return
  key --hold|--release СОЧЕТАНИЕ            зажать или отпустить: key --hold alt
  type ТЕКСТ…                               напечатать в текущей раскладке

--json — ответ как есть, для скриптов (jq). Сокет — из $ALCHEMIST_SOCKET.";

/// Строка плагина для человека: имя, включён ли, что даёт и что делает.
fn animation_layers(now: &AnimationConfig, files: &AnimationConfig) -> Vec<AnimationLayer> {
    ["default"]
        .into_iter()
        .chain(animation::KINDS)
        .map(|name| AnimationLayer {
            name: name.into(),
            about: animation::about(name).into(),
            base: animation::base(name).into(),
            config: files.layers.get(name).cloned().unwrap_or_default(),
            now: now.motion(name, None).into(),
        })
        .collect()
}

/// «open       280 мс  ease-out-cubic  окно появляется».
fn animation_line(layer: &AnimationLayer) -> String {
    let now = &layer.now;
    // У «общего» своей длительности нет, пока её не задали.
    let ms = match (now.enabled, now.duration) {
        (Some(false), _) => "выкл".into(),
        _ if layer.name == "default" && layer.config.duration.is_none() => "—".into(),
        (_, ms) => format!("{} мс", ms.unwrap_or_default()),
    };
    let curve = match now.curve {
        Some(Curve::Bezier(points)) => format!("{points:?}"),
        Some(Curve::Spring(s)) => format!("spring {}", s.spring),
        Some(named) => serde_json::to_value(named)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default(),
        None => String::new(),
    };
    let mut line = format!("{:<9}  {ms:>7}  {curve:<18}  {}", layer.name, layer.about);
    if let Some(slowdown) = now.slowdown.filter(|s| *s != 1.0) {
        line.push_str(&format!("  ×{slowdown}"));
    }
    line
}

/// Ручки плагина для настроек; `config` — его таблица в файлах.
fn knob_states(plugin: &Plugin, config: Option<&toml::Value>) -> Vec<Value> {
    let config = config.and_then(|c| c.as_table()).cloned();
    let config = Settings::new(config.unwrap_or_default());
    knob_values(plugin.knobs(), &plugin.defaults(), &config)
}

fn knob_values(knobs: &[Knob], defaults: &Settings, config: &Settings) -> Vec<Value> {
    (knobs.iter())
        .map(|knob| {
            let mut state = json!(knob);
            for (name, table) in [("default", defaults), ("config", config)] {
                if let Some(value) = knob.read(table) {
                    state[name] = json!(value);
                }
            }
            state
        })
        .collect()
}

fn plugin_line(p: &PluginState, width: usize) -> String {
    let state = match (p.built, p.enabled) {
        (false, _) => "не собран",
        (true, true) => "включён",
        (true, false) => "выключен",
    };
    let kind = match (p.layout, p.extension) {
        (true, true) => "макет, дополнение",
        (true, false) => "макет",
        (false, true) => "дополнение",
        (false, false) => "",
    };
    let mut line = format!("{:<width$}  {state:<9}", p.name);
    for part in [kind, p.about.as_str()] {
        if !part.is_empty() {
            line.push_str("  ");
            line.push_str(part);
        }
    }
    line.trim_end().to_string()
}

fn pointer_request(words: &[&str]) -> Result<Pointer> {
    let button = |name: Option<&&str>| -> Result<MouseButton> {
        let name = name.copied().unwrap_or("left");
        serde_json::from_value(Value::String(name.into()))
            .map_err(|_| anyhow::anyhow!("кнопки «{name}» нет: left, right, middle"))
    };
    let number = |s: &str| {
        s.parse::<f64>()
            .with_context(|| format!("«{s}» — не число"))
    };
    Ok(match words {
        ["move", x, y] => Pointer::Move {
            x: number(x)?,
            y: number(y)?,
        },
        ["press", rest @ ..] if rest.len() <= 1 => Pointer::Press(button(rest.first())?),
        ["release", rest @ ..] if rest.len() <= 1 => Pointer::Release(button(rest.first())?),
        ["click", rest @ ..] if rest.len() <= 1 => Pointer::Click(button(rest.first())?),
        ["scroll", steps] => Pointer::Scroll(number(steps)?),
        _ => bail!("непонятный запрос мыши; см. alchemist msg --help"),
    })
}

pub fn msg(args: &[String]) -> Result<()> {
    // Вывод оборвали (`| head`) — это не ошибка.
    let broken = |e: &anyhow::Error| {
        e.downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe)
    };
    match ask(args) {
        Err(e) if broken(&e) => Ok(()),
        other => other,
    }
}

fn ask(args: &[String]) -> Result<()> {
    let mut stdout = std::io::stdout().lock();
    let (json, args) = match args {
        [first, rest @ ..] if first == "--json" => (true, rest),
        _ => (false, args),
    };
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let request = match words.as_slice() {
        [] | ["-h" | "--help"] => {
            writeln!(stdout, "{MSG_HELP}")?;
            return Ok(());
        }
        ["windows"] => Request::Windows,
        ["workspaces"] => Request::Workspaces,
        ["monitors"] => Request::Monitors,
        ["outputs"] => Request::Outputs,
        ["focus"] => Request::Focus,
        ["mode"] => Request::Mode,
        ["keyboard"] => Request::Keyboard,
        ["plugins"] => Request::Plugins,
        ["input"] => Request::Input,
        ["animations"] => Request::Animations,
        ["events"] => Request::Events,
        ["action", action @ ..] if !action.is_empty() => Request::Action(action.join(" ")),
        ["focus-window", id] => Request::FocusWindow(id.parse().context("ID — число")?),
        ["close-window", id] => Request::CloseWindow(id.parse().context("ID — число")?),
        ["focus-workspace", monitor, number] => Request::FocusWorkspace {
            monitor: monitor.to_string(),
            number: number.parse().context("НОМЕР — число")?,
        },
        ["pointer", rest @ ..] => Request::Pointer(pointer_request(rest)?),
        ["key", flag @ ("--hold" | "--release"), combo] => Request::Hold {
            combo: combo.to_string(),
            down: *flag == "--hold",
        },
        ["key", combos @ ..] if !combos.is_empty() => {
            Request::Key(combos.iter().map(|c| c.to_string()).collect())
        }
        ["type", text @ ..] if !text.is_empty() => Request::Type(text.join(" ")),
        _ => bail!("непонятный запрос; см. alchemist msg --help"),
    };

    let path = env::var_os(SOCKET_VAR).with_context(|| {
        format!("нет {SOCKET_VAR}: alchemist msg работает внутри сеанса Alchemist")
    })?;
    let mut stream = UnixStream::connect(&path)
        .with_context(|| format!("сокет {}", PathBuf::from(&path).display()))?;
    let mut line = serde_json::to_string(&request)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;

    let mut reader = BufReader::new(stream);
    if matches!(request, Request::Events) {
        for line in reader.lines() {
            writeln!(stdout, "{}", line?)?;
            stdout.flush()?;
        }
        return Ok(());
    }
    let mut answer = String::new();
    reader.read_line(&mut answer)?;
    let value = match serde_json::from_str::<Reply>(&answer).context("ответ не разобрать")?
    {
        Reply::Ok(value) => value,
        Reply::Error(e) => bail!("{e}"),
    };
    if json {
        if !value.is_null() {
            writeln!(stdout, "{value}")?;
        }
        return Ok(());
    }
    match request {
        Request::Windows => {
            for w in serde_json::from_value::<Vec<WindowState>>(value)? {
                writeln!(stdout, "{}", window_line(&w))?;
            }
        }
        Request::Mode => match value.as_str() {
            Some(mode) => writeln!(stdout, "{mode}")?,
            None => writeln!(stdout, "обычный")?,
        },
        Request::Plugins => {
            let plugins = serde_json::from_value::<Vec<PluginState>>(value)?;
            let width = plugins.iter().map(|p| p.name.chars().count()).max();
            for p in plugins {
                writeln!(stdout, "{}", plugin_line(&p, width.unwrap_or(0)))?;
            }
        }
        Request::Input => {
            for knob in value.as_array().into_iter().flatten() {
                let text = |name: &str| knob[name].as_str().unwrap_or_default().to_owned();
                let set = (knob.get("config")).or_else(|| knob.get("default"));
                let set = set.map_or("само".into(), Value::to_string);
                writeln!(stdout, "{}  input.{} = {set}", text("group"), text("key"))?;
            }
        }
        Request::Animations => {
            for layer in serde_json::from_value::<AnimationStates>(value)?.layers {
                writeln!(stdout, "{}", animation_line(&layer))?;
            }
        }
        Request::Keyboard => {
            let keyboard = serde_json::from_value::<KeyboardState>(value)?;
            for (i, name) in keyboard.layouts.iter().enumerate() {
                let mark = if i == keyboard.active {
                    "  включена"
                } else {
                    ""
                };
                writeln!(stdout, "{}  {name}{mark}", i + 1)?;
            }
        }
        Request::Focus => match serde_json::from_value::<Option<WindowState>>(value)? {
            Some(w) => writeln!(stdout, "{}", window_line(&w))?,
            None => writeln!(stdout, "окна в фокусе нет")?,
        },
        Request::Workspaces => {
            for ws in serde_json::from_value::<Vec<WorkspaceState>>(value)? {
                if ws.windows == 0 && !ws.shown {
                    continue;
                }
                let mark = if ws.focused {
                    "  в фокусе"
                } else if ws.shown {
                    "  на экране"
                } else {
                    ""
                };
                writeln!(
                    stdout,
                    "{}:{}  {}  окон: {}{mark}",
                    ws.monitor, ws.number, ws.layout, ws.windows
                )?;
            }
        }
        Request::Outputs => {
            for o in serde_json::from_value::<Vec<OutputState>>(value)? {
                let mode = o.mode.as_deref().unwrap_or("без режима");
                if o.enabled {
                    writeln!(
                        stdout,
                        "{}  {mode}  масштаб {}  место {},{}  {}×{}  {}",
                        o.name, o.scale, o.x, o.y, o.width, o.height, o.model
                    )?;
                } else {
                    writeln!(stdout, "{}  выключен  {}", o.name, o.model)?;
                }
                for mode in o.modes {
                    writeln!(stdout, "    {mode}")?;
                }
            }
        }
        Request::Monitors => {
            for m in serde_json::from_value::<Vec<MonitorState>>(value)? {
                let mark = if m.focused { "  в фокусе" } else { "" };
                let overlay = m
                    .overlay
                    .map(|s| format!(" + поверх {s}"))
                    .unwrap_or_default();
                writeln!(
                    stdout,
                    "{}  {}×{} в {},{}  стол {}{overlay}{mark}",
                    m.name, m.width, m.height, m.x, m.y, m.workspace
                )?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn window_line(w: &WindowState) -> String {
    let place = match (&w.monitor, w.workspace, &w.workspace_name) {
        (Some(monitor), Some(ws), _) => format!("{monitor}:{ws}"),
        (Some(monitor), None, Some(name)) => format!("{monitor}:{name}"),
        (None, _, Some(name)) => format!("спрятан:{name}"),
        _ => "—".into(),
    };
    let kind = if w.fullscreen {
        "  во весь экран"
    } else if w.maximized {
        "  развёрнуто"
    } else if w.floating {
        "  плавает"
    } else {
        ""
    };
    let geometry = w
        .geometry
        .map(|[x, y, width, height]| format!("  {width}×{height} в {x},{y}"))
        .unwrap_or_default();
    let marks = if w.marks.is_empty() {
        String::new()
    } else {
        format!("  [{}]", w.marks.join(", "))
    };
    format!(
        "{:>4}  {place}  {} — {}{kind}{marks}{geometry}",
        w.id,
        w.app_id.as_deref().unwrap_or("?"),
        w.title.as_deref().unwrap_or("")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_parse() {
        let r: Request = serde_json::from_str("\"windows\"").unwrap();
        assert!(matches!(r, Request::Windows));
        let r: Request = serde_json::from_str(r#"{"action": "workspace 3"}"#).unwrap();
        assert!(matches!(r, Request::Action(a) if a == "workspace 3"));
        let r: Request =
            serde_json::from_str(r#"{"focus-workspace": {"monitor": "DP-3", "number": 2}}"#)
                .unwrap();
        assert!(matches!(r, Request::FocusWorkspace { number: 2, .. }));
        assert!(serde_json::from_str::<Request>("\"window\"").is_err());
        let r: Request = serde_json::from_str("\"plugins\"").unwrap();
        assert!(matches!(r, Request::Plugins));
    }

    #[cfg(feature = "animations")]
    #[test]
    fn animation_layers_tell_config_from_choice() {
        let files: AnimationConfig =
            toml::from_str("[open]\nduration = 280\n[default]\ncurve = \"linear\"\n").unwrap();
        let mut now = files.clone();
        now.layers.get_mut("open").unwrap().duration = Some(340);
        let layers = animation_layers(&now, &files);
        assert_eq!(layers.len(), 1 + animation::KINDS.len());
        let open = layers.iter().find(|l| l.name == "open").unwrap();
        assert_eq!(open.config.duration, Some(280), "в конфиге");
        assert_eq!(open.config.curve, None, "своей кривой нет");
        assert_eq!(open.now.duration, Some(340), "вышло");
        assert_eq!(open.now.curve, Some(Curve::Named(animation::Named::Linear)));
        assert_eq!(
            animation_line(open),
            "open        340 мс  linear              окно появляется"
        );
        assert!(animation_line(&layers[0]).contains(" — "));
        // Незаданного в ответе нет, а разбирается он обратно тем же.
        let json = serde_json::to_value(open).unwrap();
        assert_eq!(json["config"], serde_json::json!({"duration": 280}));
        assert_eq!(
            serde_json::from_value::<AnimationLayer>(json).unwrap(),
            *open
        );
    }

    #[test]
    fn plugin_lines_say_state_and_kind() {
        let mut p = PluginState {
            name: "scrolling".into(),
            about: "колонки на ленте".into(),
            built: true,
            enabled: true,
            layout: true,
            extension: false,
            actions: Vec::new(),
            knobs: Vec::new(),
        };
        assert_eq!(
            plugin_line(&p, 10),
            "scrolling   включён    макет  колонки на ленте"
        );
        p.enabled = false;
        assert!(plugin_line(&p, 10).contains("выключен"));
        let missing = PluginState {
            name: "pin".into(),
            about: String::new(),
            built: false,
            enabled: false,
            layout: false,
            extension: false,
            actions: Vec::new(),
            knobs: Vec::new(),
        };
        assert_eq!(plugin_line(&missing, 3), "pin  не собран");
    }

    #[test]
    fn pointer_requests_parse() {
        let r: Request =
            serde_json::from_str(r#"{"pointer": {"move": {"x": 10, "y": 20.5}}}"#).unwrap();
        assert!(matches!(
            r,
            Request::Pointer(Pointer::Move { x: 10.0, y: 20.5 })
        ));
        let r: Request = serde_json::from_str(r#"{"pointer": {"click": "right"}}"#).unwrap();
        assert!(matches!(
            r,
            Request::Pointer(Pointer::Click(MouseButton::Right))
        ));

        // Как их пишут в alchemist msg.
        assert_eq!(
            pointer_request(&["move", "10", "20.5"]).unwrap(),
            Pointer::Move { x: 10.0, y: 20.5 }
        );
        assert_eq!(
            pointer_request(&["press"]).unwrap(),
            Pointer::Press(MouseButton::Left)
        );
        assert_eq!(
            pointer_request(&["release", "middle"]).unwrap(),
            Pointer::Release(MouseButton::Middle)
        );
        assert_eq!(
            pointer_request(&["scroll", "-2"]).unwrap(),
            Pointer::Scroll(-2.0)
        );
        assert!(pointer_request(&["click", "fourth"]).is_err());
        assert!(pointer_request(&["move", "10"]).is_err());
    }

    #[test]
    fn input_is_off_by_default() {
        let config: crate::config::Config = toml::from_str(crate::config::DEFAULT).unwrap();
        assert!(!config.ipc.input);
        let r: Request = serde_json::from_str(r#"{"key": ["ctrl+v", "Return"]}"#).unwrap();
        assert!(matches!(r, Request::Key(k) if k == ["ctrl+v", "Return"]));
        let r: Request =
            serde_json::from_str(r#"{"hold": {"combo": "alt", "down": true}}"#).unwrap();
        assert!(matches!(r, Request::Hold { combo, down: true } if combo == "alt"));
    }

    #[test]
    fn replies_and_events_are_one_line() {
        let reply = serde_json::to_string(&Reply::Error("нет".into())).unwrap();
        assert_eq!(reply, r#"{"error":"нет"}"#);
        let line = Event::Focus(None).line();
        assert_eq!(&*line, "{\"focus\":null}\n");
    }
}
