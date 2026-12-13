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
//! "events"    поток: сразу всё состояние, дальше — что изменилось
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

use alchemist_api::WindowId;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use smithay::reexports::calloop::{
    LoopHandle,
    channel::{self, Event as ChannelEvent},
};
use tracing::{debug, info, warn};

use crate::{binds, state::Alchemist, workspace::Cover};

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
    Workspaces,
    Windows,
    Focus,
    Events,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reply {
    Ok(Value),
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MonitorState {
    pub name: String,
    pub focused: bool,
    /// Стол на экране, с 1.
    pub workspace: usize,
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
    pub fullscreen: bool,
    pub maximized: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
enum Event<'a> {
    Monitors(&'a [MonitorState]),
    Workspaces(&'a [WorkspaceState]),
    Windows(&'a [WindowState]),
    Focus(Option<&'a WindowState>),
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
}

pub struct Ipc {
    path: PathBuf,
    subscribers: Vec<SyncSender<Arc<str>>>,
    sent: Sent,
    /// Окно сменило заголовок или app_id.
    titles_changed: bool,
}

impl Ipc {
    /// Открыть сокет. Не вышло — Alchemist работает и без него.
    pub fn start(socket_name: &OsStr, handle: &LoopHandle<'static, Alchemist>) -> Option<Self> {
        match Self::bind(socket_name, handle) {
            Ok(ipc) => Some(ipc),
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
                let lines = [
                    Event::Monitors(&monitors).line(),
                    Event::Workspaces(&workspaces).line(),
                    Event::Windows(&windows).line(),
                    Event::Focus(focus.as_ref()).line(),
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
            Request::Workspaces => serde_json::to_value(self.workspace_states())?,
            Request::Windows => serde_json::to_value(self.window_states())?,
            Request::Focus => serde_json::to_value(self.focus_state(&self.window_states()))?,
            Request::Events => bail!("events — только первым запросом в соединении"),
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
                let (monitor, workspace) = ws
                    .and_then(|ws| {
                        let monitor = self.monitors.get(self.monitors.of_workspace(ws)?)?;
                        Some((monitor.name.clone(), monitor.number_of(ws)? + 1))
                    })
                    .unzip();
                WindowState {
                    id,
                    app_id: info.app_id,
                    title: info.title,
                    monitor,
                    workspace,
                    floating,
                    fullscreen: cover == Some(Cover::Fullscreen),
                    maximized: cover == Some(Cover::Maximized),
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
  action ДЕЙСТВИЕ…                          действие, как в [binds]: action workspace 3
  focus-window ID | close-window ID         окно по номеру из windows
  focus-workspace МОНИТОР НОМЕР             стол на этом мониторе
  events                                    поток событий, строками JSON

--json — ответ как есть, для скриптов (jq). Сокет — из $ALCHEMIST_SOCKET.";

pub fn msg(args: &[String]) -> Result<()> {
    let (json, args) = match args {
        [first, rest @ ..] if first == "--json" => (true, rest),
        _ => (false, args),
    };
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let request = match words.as_slice() {
        [] | ["-h" | "--help"] => {
            println!("{MSG_HELP}");
            return Ok(());
        }
        ["windows"] => Request::Windows,
        ["workspaces"] => Request::Workspaces,
        ["monitors"] => Request::Monitors,
        ["focus"] => Request::Focus,
        ["events"] => Request::Events,
        ["action", action @ ..] if !action.is_empty() => Request::Action(action.join(" ")),
        ["focus-window", id] => Request::FocusWindow(id.parse().context("ID — число")?),
        ["close-window", id] => Request::CloseWindow(id.parse().context("ID — число")?),
        ["focus-workspace", monitor, number] => Request::FocusWorkspace {
            monitor: monitor.to_string(),
            number: number.parse().context("НОМЕР — число")?,
        },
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
        let mut out = std::io::stdout().lock();
        for line in reader.lines() {
            writeln!(out, "{}", line?)?;
            out.flush()?;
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
            println!("{value}");
        }
        return Ok(());
    }
    match request {
        Request::Windows => {
            for w in serde_json::from_value::<Vec<WindowState>>(value)? {
                println!("{}", window_line(&w));
            }
        }
        Request::Focus => match serde_json::from_value::<Option<WindowState>>(value)? {
            Some(w) => println!("{}", window_line(&w)),
            None => println!("окна в фокусе нет"),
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
                println!(
                    "{}:{}  {}  окон: {}{mark}",
                    ws.monitor, ws.number, ws.layout, ws.windows
                );
            }
        }
        Request::Monitors => {
            for m in serde_json::from_value::<Vec<MonitorState>>(value)? {
                let mark = if m.focused { "  в фокусе" } else { "" };
                println!(
                    "{}  {}×{} в {},{}  стол {}{mark}",
                    m.name, m.width, m.height, m.x, m.y, m.workspace
                );
            }
        }
        _ => {}
    }
    Ok(())
}

fn window_line(w: &WindowState) -> String {
    let place = match (&w.monitor, w.workspace) {
        (Some(monitor), Some(ws)) => format!("{monitor}:{ws}"),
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
    format!(
        "{:>4}  {place}  {} — {}{kind}",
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
    }

    #[test]
    fn replies_and_events_are_one_line() {
        let reply = serde_json::to_string(&Reply::Error("нет".into())).unwrap();
        assert_eq!(reply, r#"{"error":"нет"}"#);
        let line = Event::Focus(None).line();
        assert_eq!(&*line, "{\"focus\":null}\n");
    }
}
