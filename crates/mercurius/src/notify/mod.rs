//! Уведомления: сервер org.freedesktop.Notifications на шине сеанса и
//! карточки в углу экрана, каждая — своей поверхностью поверх окон (под
//! мышью и клавиатурой не мешают остальному экрану). Новая — сверху,
//! старые съезжают; закрылась — подтягиваются.
//!
//! `mercurius notify` — сервер; `mercurius notify send ЗАГОЛОВОК [ТЕКСТ]` —
//! прислать уведомление (проверить), `dismiss` — закрыть все, `dnd
//! [on|off|toggle]` — «не беспокоить»: карточки не показываются, кроме
//! критических, `center [open|close|toggle]` — центр уведомлений с
//! историей пропущенного (фича `notify-center`).

mod card;
#[cfg(feature = "notify-center")]
mod center;
#[cfg(feature = "notify-center")]
mod history;
#[cfg(feature = "notify-center")]
mod quiet;
#[cfg(feature = "notify-center")]
mod session;

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, bail};
use mercurius::{
    config::Layers,
    layout::Group,
    shell::{Button, Edges, KeyboardMode, LayerSpec, Level, Program, Shell, Spec, SurfaceId, run},
    text::Fonts,
    theme::ThemeSource,
    ui::Ui,
    widget::{Key, Response},
};
use serde::Deserialize;
use tracing::{info, warn};
use vello_cpu::kurbo::Point;
use zbus::zvariant::{OwnedValue, Value};

use self::card::{Card, Note};
use crate::clock;

const BUILTIN: &str = include_str!("../../notify.toml");
const PATH: &str = "/org/freedesktop/Notifications";
const IFACE: &str = "org.freedesktop.Notifications";

const CONFIG: u64 = 1;
/// Таймер карточки: `EXPIRE | id`.
const EXPIRE: u64 = 1 << 40;
/// Закрыть поверхность после анимации: `GONE | id`.
const GONE: u64 = 2 << 40;

/// Почему закрылось (по спецификации).
#[derive(Clone, Copy)]
enum Reason {
    Expired = 1,
    Dismissed = 2,
    Closed = 3,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[cfg_attr(not(feature = "notify-center"), allow(dead_code))]
struct Config {
    width: u32,
    position: Position,
    /// От края экрана: по вертикали и по горизонтали.
    margin: [i32; 2],
    gap: i32,
    timeout: f64,
    critical_timeout: f64,
    max: usize,
    icons: bool,
    do_not_disturb: bool,
    history: HistoryConfig,
    center: CenterConfig,
    quiet: QuietConfig,
}

/// История: что пришло и ушло.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[cfg_attr(not(feature = "notify-center"), allow(dead_code))]
struct HistoryConfig {
    enable: bool,
    /// Записей не больше: самые старые забываются.
    limit: usize,
    /// Хранить на диске ($XDG_STATE_HOME), права 0600.
    persist: bool,
    /// Программы, чью историю не хранить.
    ignore: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[cfg_attr(not(feature = "notify-center"), allow(dead_code))]
struct CenterConfig {
    enable: bool,
    width: u32,
    /// От краёв: сверху и снизу, справа.
    margin: [i32; 2],
    /// Писать число пропущенного в файл состояния — по нему панель
    /// показывает его у ☽ (если у неё самой `[dnd] badge` включён).
    badge: bool,
}

/// «Не беспокоить» по расписанию.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[cfg_attr(not(feature = "notify-center"), allow(dead_code))]
struct QuietConfig {
    enable: bool,
    /// «23:00».
    from: String,
    to: String,
    /// В какие дни начинается тишина: `mon`…`sun` или `пн`…`вс`; пусто —
    /// каждый день.
    days: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Position {
    TopRight,
    TopLeft,
    Top,
    BottomRight,
    BottomLeft,
    Bottom,
}

impl Position {
    fn top(self) -> bool {
        matches!(self, Self::TopRight | Self::TopLeft | Self::Top)
    }
    fn edges(self) -> Edges {
        let (top, bottom) = if self.top() {
            (true, false)
        } else {
            (false, true)
        };
        let left = matches!(self, Self::TopLeft | Self::BottomLeft);
        let right = matches!(self, Self::TopRight | Self::BottomRight);
        Edges {
            top,
            bottom,
            left,
            right,
        }
    }
}

/// Что приходит в главный поток.
enum Incoming {
    Show(Note),
    Close(u32),
    Dismiss,
    /// «Не беспокоить» переключили: уже в общем флаге, тут — запомнить и
    /// сообщить панели.
    Dnd(bool),
    /// Центр: `Some(true)` — открыть, `Some(false)` — закрыть, `None` —
    /// переключить.
    Center(Option<bool>),
}

/// Сервер на шине: отдаёт всё главному потоку.
struct Server {
    sender: mercurius::shell::Sender,
    next: Arc<AtomicU32>,
    config: Arc<std::sync::Mutex<Config>>,
}

fn hint_str(hints: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    match &**hints.get(key)? {
        Value::Str(s) => Some(s.to_string()),
        _ => None,
    }
}

fn hint_bool(hints: &HashMap<String, OwnedValue>, key: &str) -> bool {
    match hints.get(key).map(|v| &**v) {
        Some(Value::Bool(b)) => *b,
        Some(Value::U8(v)) => *v != 0,
        Some(Value::I32(v)) => *v != 0,
        Some(Value::U32(v)) => *v != 0,
        _ => false,
    }
}

fn hint_u8(hints: &HashMap<String, OwnedValue>, key: &str) -> Option<u8> {
    match &**hints.get(key)? {
        Value::U8(v) => Some(*v),
        Value::U32(v) => u8::try_from(*v).ok(),
        Value::I32(v) => u8::try_from(*v).ok(),
        _ => None,
    }
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: String,
        replaces_id: u32,
        app_icon: String,
        summary: String,
        body: String,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> u32 {
        let id = if replaces_id != 0 {
            replaces_id
        } else {
            self.next.fetch_add(1, Ordering::Relaxed)
        };
        let config = self.config.lock().map(|c| c.clone()).ok();
        let critical = hint_u8(&hints, "urgency") == Some(2);
        let seconds = |s: f64| (s > 0.0).then(|| Duration::from_secs_f64(s));
        let timeout = match expire_timeout {
            0 => None,
            ms if ms > 0 => Some(Duration::from_millis(ms as u64)),
            _ => config.as_ref().and_then(|c| {
                if critical {
                    seconds(c.critical_timeout)
                } else {
                    seconds(c.timeout)
                }
            }),
        };
        let icons = config.as_ref().is_none_or(|c| c.icons);
        let icon = if !icons {
            String::new()
        } else if !app_icon.is_empty() {
            app_icon
        } else {
            hint_str(&hints, "image-path")
                .or_else(|| hint_str(&hints, "image_path"))
                .or_else(|| hint_str(&hints, "desktop-entry"))
                .unwrap_or_default()
        };
        let pairs: Vec<(String, String)> = actions
            .chunks_exact(2)
            .map(|p| (p[0].clone(), card::plain(&p[1])))
            .collect();
        let default_action = pairs.iter().any(|(k, _)| k == "default");
        let t = clock::now();
        let note = Note {
            id,
            app: if app_name.is_empty() {
                "—".into()
            } else {
                app_name
            },
            icon: icon
                .strip_prefix("file://")
                .map_or(icon.clone(), String::from),
            summary: card::plain(&summary),
            body: card::plain(&body),
            actions: pairs
                .into_iter()
                .filter(|(k, _)| k != "default")
                .take(3)
                .collect(),
            default_action,
            critical,
            timeout,
            time: format!("{:02}:{:02}", t.hour, t.minute),
            transient: hint_bool(&hints, "transient"),
            sender: header.sender().map(|s| s.to_string()),
        };
        let _ = self.sender.send(Box::new(Incoming::Show(note)));
        id
    }

    fn close_notification(&self, id: u32) {
        let _ = self.sender.send(Box::new(Incoming::Close(id)));
    }

    fn get_capabilities(&self) -> Vec<String> {
        ["body", "actions", "icon-static"]
            .map(String::from)
            .to_vec()
    }

    fn get_server_information(&self) -> (String, String, String, String) {
        (
            "Mercurius".into(),
            "Alchemist".into(),
            env!("CARGO_PKG_VERSION").into(),
            "1.2".into(),
        )
    }
}

struct Shown {
    id: u32,
    surface: SurfaceId,
    height: i32,
    /// Уходит: ждёт конца анимации.
    leaving: bool,
    /// Уже стоит на своём месте: дальше съезжает плавно, а не прыгает.
    placed: bool,
}

struct Notify {
    config: Config,
    shared: Arc<std::sync::Mutex<Config>>,
    layers: Layers,
    bus: Option<zbus::blocking::Connection>,
    fonts: Fonts,
    /// Новые — в начале.
    shown: Vec<Shown>,
    /// «Не беспокоить»: общий с потоком сокета — он отвечает команде сам.
    dnd: Arc<AtomicBool>,
    next: Arc<AtomicU32>,
    /// Что последним записано в файл состояния: «не беспокоить» и число
    /// пропущенного.
    published: Option<(bool, usize)>,
    #[cfg(feature = "notify-center")]
    extra: session::Extra,
}

fn socket() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    Some(PathBuf::from(dir).join(format!("mercurius-notify.{display}.sock")))
}

/// Файл с «не беспокоить» (`on` или `off`) рядом с сокетом: панель следит
/// за ним и показывает значок. Нет файла — сервер не запущен.
pub fn dnd_path() -> Option<PathBuf> {
    socket().map(|s| s.with_extension("dnd"))
}

/// Файл состояния: первая строка — `on` или `off`, вторая — сколько
/// пропущено (панель показывает его у ☽).
fn write_state(on: bool, missed: usize) {
    let Some(path) = dnd_path() else { return };
    let tmp = path.with_extension("dnd.new");
    let text = format!("{}\n{missed}\n", if on { "on" } else { "off" });
    // Через переименование: панель не прочтёт полфайла.
    if let Err(e) = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &path)) {
        warn!("уведомления: {}: {e}", path.display());
    }
}

pub fn main(args: &[String], theme_path: Option<PathBuf>) -> Result<()> {
    match args.first().map(String::as_str) {
        None => {}
        Some("send") => {
            let summary = args.get(1).context("send ЗАГОЛОВОК [ТЕКСТ]")?;
            let body = args.get(2).map_or("", String::as_str);
            return send(summary, body);
        }
        Some(verb @ ("dismiss" | "dnd")) => {
            let path = socket().context("нет XDG_RUNTIME_DIR")?;
            let mut stream = UnixStream::connect(&path)
                .with_context(|| format!("сервер уведомлений не запущен ({})", path.display()))?;
            let arg = args.get(1).map_or("toggle", String::as_str);
            if verb == "dismiss" {
                stream.write_all(b"dismiss\n")?;
                return Ok(());
            }
            if !matches!(arg, "on" | "off" | "toggle" | "status") {
                bail!("dnd: on, off, toggle или status, а не «{arg}»");
            }
            stream.write_all(format!("dnd {arg}\n").as_bytes())?;
            let mut reply = String::new();
            BufReader::new(stream).read_line(&mut reply)?;
            let on = reply.trim() == "on";
            println!(
                "не беспокоить: {}",
                if on {
                    "включено"
                } else {
                    "выключено"
                }
            );
            return Ok(());
        }
        Some("center") => {
            let arg = args.get(1).map_or("toggle", String::as_str);
            if !matches!(arg, "open" | "close" | "toggle") {
                bail!("center: open, close или toggle, а не «{arg}»");
            }
            if cfg!(not(feature = "notify-center")) {
                bail!("центр уведомлений не собран (фича notify-center)");
            }
            let path = socket().context("нет XDG_RUNTIME_DIR")?;
            let mut stream = UnixStream::connect(&path)
                .with_context(|| format!("сервер уведомлений не запущен ({})", path.display()))?;
            stream.write_all(format!("center {arg}\n").as_bytes())?;
            return Ok(());
        }
        Some(other) => bail!("уведомления: непонятный аргумент «{other}»; см. mercurius --help"),
    }
    let source = ThemeSource::new(theme_path);
    let theme = source.load()?;
    let layers = Layers::new("notify.toml", BUILTIN);
    let config: Config = layers.load()?;
    let notify = Notify {
        #[cfg(feature = "notify-center")]
        extra: session::Extra::new(&config),
        published: None,
        dnd: Arc::new(AtomicBool::new(config.do_not_disturb)),
        shared: Arc::new(std::sync::Mutex::new(config.clone())),
        config,
        layers,
        bus: None,
        fonts: Fonts::new(),
        shown: Vec::new(),
        next: Arc::new(AtomicU32::new(1)),
    };
    run(notify, theme, Some(source))
}

/// Прислать уведомление, как любая программа.
fn send(summary: &str, body: &str) -> Result<()> {
    let bus = zbus::blocking::Connection::session().context("шина сеанса")?;
    let hints: HashMap<&str, Value> = HashMap::new();
    let reply = bus.call_method(
        Some(IFACE),
        PATH,
        Some(IFACE),
        "Notify",
        &(
            "mercurius",
            0u32,
            "",
            summary,
            body,
            Vec::<&str>::new(),
            hints,
            -1i32,
        ),
    )?;
    let id: u32 = reply.body().deserialize()?;
    println!("{id}");
    Ok(())
}

impl Notify {
    fn connect(&mut self, shell: &Shell) -> Result<()> {
        let server = Server {
            sender: shell.sender(),
            next: self.next.clone(),
            config: self.shared.clone(),
        };
        let bus = zbus::blocking::connection::Builder::session()?
            .name(IFACE)?
            .serve_at(PATH, server)?
            .build()
            .context("имя org.freedesktop.Notifications занято другим сервером уведомлений?")?;
        info!("уведомления: слушаю на шине сеанса");
        self.bus = Some(bus);
        Ok(())
    }

    fn listen(&self, shell: &Shell) -> Result<()> {
        let path = socket().context("нет XDG_RUNTIME_DIR")?;
        let _ = std::fs::remove_file(&path);
        let listener =
            UnixListener::bind(&path).with_context(|| format!("сокет {}", path.display()))?;
        let sender = shell.sender();
        let dnd = self.dnd.clone();
        std::thread::Builder::new()
            .name("notify-socket".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut line = String::new();
                    if BufReader::new(&stream).read_line(&mut line).is_err() {
                        continue;
                    }
                    let was = dnd.load(Ordering::Relaxed);
                    let mut words = line.split_whitespace().collect::<Vec<_>>();
                    // Центра нет — ☽ на панели хотя бы переключает тишину.
                    if cfg!(not(feature = "notify-center")) && words.first() == Some(&"center") {
                        words = vec!["dnd", "toggle"];
                    }
                    let incoming = match words[..] {
                        ["dismiss"] => Incoming::Dismiss,
                        ["center", word] => Incoming::Center(match word {
                            "open" => Some(true),
                            "close" => Some(false),
                            _ => None,
                        }),
                        ["dnd", word] => {
                            let to = match word {
                                "on" => true,
                                "off" => false,
                                "status" => was,
                                _ => !was,
                            };
                            dnd.store(to, Ordering::Relaxed);
                            let reply = if to { "on\n" } else { "off\n" };
                            let _ = (&stream).write_all(reply.as_bytes());
                            if to == was {
                                continue;
                            }
                            // Файл для панели пишет главный поток: в нём ещё
                            // и число пропущенного.
                            Incoming::Dnd(to)
                        }
                        _ => continue,
                    };
                    if sender.send(Box::new(incoming)).is_err() {
                        return;
                    }
                }
            })?;
        Ok(())
    }

    fn signal(&self, name: &str, body: &(impl serde::Serialize + zbus::zvariant::DynamicType)) {
        if let Some(bus) = &self.bus
            && let Err(e) = bus.emit_signal(None::<&str>, PATH, IFACE, name, body)
        {
            warn!("уведомления: сигнал {name}: {e}");
        }
    }

    fn show(&mut self, shell: &mut Shell, note: Note) {
        // В историю — и не показывать карточку, если тихо или открыт центр.
        if self.arrive(shell, &note) {
            return;
        }
        let now = shell.now();
        let width = f64::from(self.config.width);
        let height = card::height(&mut self.fonts, shell.theme(), &note, width).ceil() as i32;
        let id = note.id;
        let timeout = note.timeout;
        // Заменить на месте: то же уведомление обновилось.
        if let Some(i) = self.shown.iter().position(|s| s.id == id && !s.leaving) {
            let surface = self.shown[i].surface;
            if let Some(card) = shell.ui(surface).and_then(|ui| ui.get_mut::<Card>("card")) {
                card.set_note(note);
            }
            self.shown[i].height = height;
            shell.resize(surface, self.config.width, height as u32);
            self.restack(shell);
        } else {
            let mut ui = Ui::new(shell.theme().clone(), "Уведомление")
                .root(Group::column().padding(0.0).gap(0.0))
                .transparent();
            ui.push(Card::new("card", note));
            let motion = shell.theme().motion("notification", "open", "notification");
            ui.set_revealed(0.0);
            let rise = if self.config.position.top() {
                -10.0
            } else {
                10.0
            };
            ui.reveal(1.0, rise, &motion, now);
            let spec = LayerSpec {
                namespace: "mercurius-notification".into(),
                level: Level::Overlay,
                edges: self.config.position.edges(),
                width: self.config.width,
                height: height as u32,
                exclusive: 0,
                margin: [0; 4],
                keyboard: KeyboardMode::None,
                output: None,
            };
            match shell.open(Spec::Layer(spec), ui) {
                Ok(surface) => self.shown.insert(
                    0,
                    Shown {
                        id,
                        surface,
                        height,
                        leaving: false,
                        placed: false,
                    },
                ),
                Err(e) => {
                    warn!("уведомление не показать: {e:#}");
                    return;
                }
            }
            // Лишние — самые старые — уходят.
            let alive: Vec<u32> = self
                .shown
                .iter()
                .filter(|s| !s.leaving)
                .map(|s| s.id)
                .collect();
            for &old in alive.iter().skip(self.config.max.max(1)) {
                self.close(shell, old, Reason::Expired);
            }
            self.restack(shell);
        }
        if let Some(t) = timeout {
            shell.after(t, EXPIRE | u64::from(id));
        }
    }

    /// Расставить карточки одну под другой. Новая встаёт на место сразу,
    /// остальные съезжают анимацией `notification.move`: на место
    /// ушедшей, вниз под новую, за выросшей соседкой.
    fn restack(&mut self, shell: &mut Shell) {
        let motion = shell.theme().motion("notification", "move", "notification");
        let stack: Vec<_> = self.shown.iter().map(|s| (s.height, s.leaving)).collect();
        for (s, margin) in self.shown.iter_mut().zip(margins(&self.config, &stack)) {
            if s.placed {
                shell.slide_margin(s.surface, margin, &motion);
            } else {
                shell.set_margin(s.surface, margin);
                s.placed = true;
            }
        }
    }

    fn close(&mut self, shell: &mut Shell, id: u32, reason: Reason) {
        let Some(s) = self.shown.iter_mut().find(|s| s.id == id && !s.leaving) else {
            return;
        };
        s.leaving = true;
        let surface = s.surface;
        self.left(shell, id, reason);
        let now = shell.now();
        let motion = shell
            .theme()
            .motion("notification", "close", "notification");
        if let Some(ui) = shell.ui(surface) {
            ui.reveal(0.0, 0.0, &motion, now);
        }
        // `length` — с замедлением (`slowdown`): иначе закроется на полпути.
        shell.after(
            motion.length() + Duration::from_millis(16),
            GONE | u64::from(id),
        );
        self.signal("NotificationClosed", &(id, reason as u32));
        self.restack(shell);
    }

    fn by_surface(&self, surface: SurfaceId) -> Option<u32> {
        self.shown
            .iter()
            .find(|s| s.surface == surface && !s.leaving)
            .map(|s| s.id)
    }
}

impl Notify {
    /// Сообщить панели, что поменялось: файл состояния.
    fn publish(&mut self) {
        let on = self.dnd.load(Ordering::Relaxed);
        let missed = if self.config.center.badge {
            self.missed_count()
        } else {
            0
        };
        if self.published != Some((on, missed)) {
            self.published = Some((on, missed));
            write_state(on, missed);
        }
    }
}

/// Без `notify-center`: только «не беспокоить», как раньше.
#[cfg(not(feature = "notify-center"))]
impl Notify {
    fn missed_count(&self) -> usize {
        0
    }
    fn arrive(&mut self, _: &mut Shell, note: &Note) -> bool {
        self.dnd.load(Ordering::Relaxed) && !note.critical
    }
    fn left(&mut self, _: &mut Shell, _: u32, _: Reason) {}
    fn withdrawn(&mut self, _: &mut Shell, _: u32) {}
    fn quiet_manual(&mut self, _: &mut Shell, _: bool) {
        // Флаг уже переключил поток сокета.
        self.publish();
    }
    fn quiet_reload(&mut self, _: &mut Shell, old: &Config) {
        if self.config.do_not_disturb != old.do_not_disturb {
            self.dnd
                .store(self.config.do_not_disturb, Ordering::Relaxed);
            self.publish();
        }
    }
    fn center_command(&mut self, _: &mut Shell, _: Option<bool>) {}
    fn is_center(&self, _: SurfaceId) -> bool {
        false
    }
    fn center_response(&mut self, _: &mut Shell, _: SurfaceId) {}
    fn center_click(&mut self, _: &mut Shell, _: SurfaceId, _: Point) {}
    fn center_key(&mut self, _: &mut Shell, _: SurfaceId, _: &Key) -> bool {
        false
    }
    fn center_closed(&mut self, _: SurfaceId) -> bool {
        false
    }
    fn session_timer(&mut self, _: &mut Shell, _: u64) -> bool {
        false
    }
    fn start_session(&mut self, _: &mut Shell) {
        self.publish();
    }
}

/// Отступы карточек (сверху, справа, снизу, слева) по порядку, от
/// новой: каждая — под предыдущей. Уходящая (`true`) остаётся, где была, и
/// места не занимает — следующие встают на её место.
fn margins(config: &Config, stack: &[(i32, bool)]) -> Vec<[i32; 4]> {
    let [vertical, horizontal] = config.margin;
    let top = config.position.top();
    let mut offset = vertical;
    let mut out = Vec::with_capacity(stack.len());
    for &(height, leaving) in stack {
        out.push(if top {
            [offset, horizontal, 0, horizontal]
        } else {
            [0, horizontal, offset, horizontal]
        });
        if !leaving {
            offset += height + config.gap;
        }
    }
    out
}

impl Program for Notify {
    fn start(&mut self, shell: &mut Shell) {
        for watch in self.layers.watch() {
            shell.watch(watch, CONFIG);
        }
        if let Err(e) = self.connect(shell) {
            warn!("уведомления: {e:#}");
            shell.exit();
            return;
        }
        if let Err(e) = self.listen(shell) {
            warn!("уведомления: {e:#}");
        }
        self.start_session(shell);
    }

    fn response(&mut self, shell: &mut Shell, surface: SurfaceId, _: &str, response: Response) {
        if self.is_center(surface) {
            self.center_response(shell, surface);
            return;
        }
        let Some(id) = self.by_surface(surface) else {
            return;
        };
        let note = self
            .shown
            .iter()
            .find(|s| s.id == id)
            .and_then(|s| shell.ui(s.surface))
            .and_then(|ui| ui.get_mut::<Card>("card"))
            .map(|c| c.note().clone());
        let Some(note) = note else { return };
        match response {
            Response::Clicked => {
                if note.default_action {
                    self.signal("ActionInvoked", &(id, "default"));
                }
                self.close(shell, id, Reason::Dismissed);
            }
            Response::Selected(i) => {
                if let Some((key, _)) = note.actions.get(i) {
                    self.signal("ActionInvoked", &(id, key.as_str()));
                }
                self.close(shell, id, Reason::Dismissed);
            }
            _ => {}
        }
    }

    fn key(&mut self, shell: &mut Shell, surface: SurfaceId, key: &Key) -> bool {
        self.is_center(surface) && self.center_key(shell, surface, key)
    }

    fn click(&mut self, shell: &mut Shell, surface: SurfaceId, at: Point, button: Button) {
        if self.is_center(surface) {
            if button == Button::Right {
                self.center_click(shell, surface, at);
            }
            return;
        }
        match button {
            // Правой — закрыть, не делая ничего.
            Button::Right => {
                if let Some(id) = self.by_surface(surface) {
                    self.close(shell, id, Reason::Dismissed);
                }
            }
            // Средней — закрыть все.
            Button::Middle => {
                let ids: Vec<u32> = self.shown.iter().map(|s| s.id).collect();
                for id in ids {
                    self.close(shell, id, Reason::Dismissed);
                }
            }
        }
    }

    fn closed(&mut self, shell: &mut Shell, surface: SurfaceId) {
        self.center_closed(surface);
        shell.close(surface);
        self.shown.retain(|s| s.surface != surface);
        self.restack(shell);
    }

    fn timer(&mut self, shell: &mut Shell, token: u64) {
        if self.session_timer(shell, token) {
            return;
        }
        let id = (token & 0xffff_ffff) as u32;
        if token & !0xffff_ffff == EXPIRE {
            let Some(s) = self.shown.iter().find(|s| s.id == id && !s.leaving) else {
                return;
            };
            // Мышь над карточкой — пусть читают.
            let hovered = shell
                .ui(s.surface)
                .and_then(|ui| ui.get_mut::<Card>("card"))
                .is_some_and(|c| c.hovered());
            if hovered {
                shell.after(Duration::from_secs(1), token);
            } else {
                self.close(shell, id, Reason::Expired);
            }
        } else if token & !0xffff_ffff == GONE
            && let Some(i) = self.shown.iter().position(|s| s.id == id && s.leaving)
        {
            let s = self.shown.remove(i);
            shell.close(s.surface);
            self.restack(shell);
        }
    }

    fn message(&mut self, shell: &mut Shell, message: Box<dyn std::any::Any + Send>) {
        let Ok(incoming) = message.downcast::<Incoming>() else {
            return;
        };
        match *incoming {
            Incoming::Show(note) => self.show(shell, note),
            Incoming::Close(id) => {
                self.close(shell, id, Reason::Closed);
                self.withdrawn(shell, id);
            }
            Incoming::Dismiss => {
                let ids: Vec<u32> = self.shown.iter().map(|s| s.id).collect();
                for id in ids {
                    self.close(shell, id, Reason::Dismissed);
                }
            }
            Incoming::Dnd(on) => {
                info!(
                    "уведомления: не беспокоить — {}",
                    if on { "да" } else { "нет" }
                );
                self.quiet_manual(shell, on);
            }
            Incoming::Center(want) => self.center_command(shell, want),
        }
    }

    fn watched(&mut self, shell: &mut Shell, token: u64) {
        if token != CONFIG {
            return;
        }
        match self.layers.reload::<Config>() {
            Ok(None) => {}
            Ok(Some(config)) => {
                info!("уведомления: настройки перечитаны");
                if let Ok(mut shared) = self.shared.lock() {
                    *shared = config.clone();
                }
                let old = std::mem::replace(&mut self.config, config);
                // Ключ `do-not-disturb` главнее ручного выбора, только если
                // его поменяли: иначе любая правка настроек (и пересборка
                // системы) сбрасывала бы то, что включили командой.
                self.quiet_reload(shell, &old);
            }
            Err(e) => warn!("уведомления: настройки не перечитать: {e:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_config_parses() {
        let config: Config = Layers::with_user(BUILTIN, PathBuf::from("/nonexistent"))
            .load()
            .unwrap();
        assert!(config.width >= 200 && config.max >= 1);
        assert_eq!(config.position.edges().top, config.position.top());
    }

    #[test]
    fn cards_close_the_gap() {
        let config: Config = Layers::with_user(BUILTIN, PathBuf::from("/nonexistent"))
            .load()
            .unwrap();
        let [v, h] = config.margin;
        let gap = config.gap;
        let at = |m: [i32; 4]| if config.position.top() { m[0] } else { m[2] };
        let all = margins(&config, &[(100, false), (90, false), (80, false)]);
        let tops: Vec<i32> = all.iter().map(|&m| at(m)).collect();
        assert_eq!(tops, [v, v + 100 + gap, v + 190 + 2 * gap]);
        assert!(all.iter().all(|m| m[1] == h && m[3] == h));
        // Верхняя уходит: она гаснет на месте, остальные встают выше.
        let leaving = margins(&config, &[(100, true), (90, false), (80, false)]);
        let tops: Vec<i32> = leaving.iter().map(|&m| at(m)).collect();
        assert_eq!(tops, [v, v, v + 90 + gap]);
    }

    #[test]
    fn hints_are_read() {
        let mut hints = HashMap::new();
        hints.insert("urgency".to_string(), OwnedValue::from(2u8));
        hints.insert(
            "image-path".to_string(),
            OwnedValue::try_from(Value::from("/tmp/x.png")).unwrap(),
        );
        assert_eq!(hint_u8(&hints, "urgency"), Some(2));
        assert_eq!(
            hint_str(&hints, "image-path").as_deref(),
            Some("/tmp/x.png")
        );
        assert_eq!(hint_str(&hints, "nope"), None);
    }
}
