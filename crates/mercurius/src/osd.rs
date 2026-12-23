//! Всплывающий указатель (OSD): громкость и яркость. Служба держится
//! спрятанной и по сокету показывает плашку внизу экрана — подпись, тонкая
//! шкала, число; повторные нажатия только двигают шкалу и продлевают
//! показ. Без службы команды делают своё молча.
//!
//! `mercurius osd` — служба; `mercurius osd volume up|down|mute`,
//! `mercurius osd brightness up|down` — на клавиши.

use std::{
    any::Any,
    io::{BufRead, BufReader, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    time::Duration,
};

use accesskit::{Node, Role};
use anyhow::{Context, Result, bail};
use mercurius::{
    config::Layers,
    layout::{Align, Group},
    paint::Painter,
    shell::{Edges, KeyboardMode, LayerSpec, Level, Program, Shell, Spec, SurfaceId, run},
    text::TextStyle,
    theme::ThemeSource,
    ui::Ui,
    widget::{Cx, Grow, Input, Response, Widget, bounds},
    widgets::Label,
};
use serde::Deserialize;
use tracing::{info, warn};
use transmutatio::Tween;
use vello_cpu::kurbo::Rect;

use crate::audio::{self, Backlight};

const BUILTIN: &str = include_str!("../osd.toml");
const CONFIG: u64 = 1;
const HIDE: u64 = 1 << 32;
const GONE: u64 = 2 << 32;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    position: Position,
    margin: i32,
    width: u32,
    timeout: f64,
    volume_step: u32,
    volume_max: u32,
    brightness_step: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Position {
    Bottom,
    Top,
    Center,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    VolumeUp,
    VolumeDown,
    Mute,
    BrightnessUp,
    BrightnessDown,
}

impl Command {
    fn parse(words: &[&str]) -> Option<Self> {
        Some(match words {
            ["volume", "up"] => Self::VolumeUp,
            ["volume", "down"] => Self::VolumeDown,
            ["volume", "mute"] => Self::Mute,
            ["brightness", "up"] => Self::BrightnessUp,
            ["brightness", "down"] => Self::BrightnessDown,
            _ => return None,
        })
    }

    /// Сделать и сказать, что теперь: подпись, доля 0–1, число, приглушено.
    fn run(self, c: &Config) -> Option<(&'static str, f64, String, bool)> {
        match self {
            Self::VolumeUp | Self::VolumeDown | Self::Mute => {
                match self {
                    Self::Mute => audio::toggle_mute(),
                    _ => audio::change(self == Self::VolumeUp, c.volume_step, c.volume_max),
                }
                let a = audio::get()?;
                let full = f64::from(c.volume_max.max(100));
                let text = if a.muted {
                    "выкл".to_string()
                } else {
                    a.percent.to_string()
                };
                Some(("звук", f64::from(a.percent) / full, text, a.muted))
            }
            Self::BrightnessUp | Self::BrightnessDown => {
                let light = Backlight::find()?;
                if let Err(e) = light.change(self == Self::BrightnessUp, c.brightness_step) {
                    warn!("яркость: {e:#}");
                }
                let p = light.percent()?;
                Some(("яркость", f64::from(p) / 100.0, p.to_string(), false))
            }
        }
    }
}

fn socket() -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")?;
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    Some(PathBuf::from(dir).join(format!("mercurius-osd.{display}.sock")))
}

pub fn main(args: &[String], theme_path: Option<PathBuf>) -> Result<()> {
    let layers = Layers::new("osd.toml", BUILTIN);
    let config: Config = layers.load()?;
    if !args.is_empty() {
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let Some(command) = Command::parse(&words) else {
            bail!("osd: непонятно «{}»; см. mercurius --help", args.join(" "));
        };
        // Служба жива — пусть она (с картинкой); нет — сами, молча.
        if let Some(path) = socket()
            && let Ok(mut stream) = UnixStream::connect(&path)
        {
            stream.write_all(format!("{}\n", args.join(" ")).as_bytes())?;
            return Ok(());
        }
        command.run(&config);
        return Ok(());
    }
    let source = ThemeSource::new(theme_path);
    let theme = source.load()?;
    let osd = Osd {
        config,
        layers,
        surface: None,
        hiding: false,
        shows: 0,
    };
    run(osd, theme, Some(source))
}

struct Osd {
    config: Config,
    layers: Layers,
    surface: Option<SurfaceId>,
    hiding: bool,
    /// Номер показа: таймер старого показа не прячет новый.
    shows: u64,
}

impl Osd {
    fn listen(&self, shell: &Shell) -> Result<()> {
        let path = socket().context("нет XDG_RUNTIME_DIR")?;
        if UnixStream::connect(&path).is_ok() {
            bail!("osd уже запущен ({})", path.display());
        }
        let _ = std::fs::remove_file(&path);
        let listener =
            UnixListener::bind(&path).with_context(|| format!("сокет {}", path.display()))?;
        let sender = shell.sender();
        std::thread::Builder::new()
            .name("osd-socket".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let mut line = String::new();
                    if BufReader::new(stream).read_line(&mut line).is_err() {
                        continue;
                    }
                    let words: Vec<&str> = line.split_whitespace().collect();
                    if let Some(command) = Command::parse(&words)
                        && sender.send(Box::new(command)).is_err()
                    {
                        return;
                    }
                }
            })?;
        Ok(())
    }

    fn show(&mut self, shell: &mut Shell, label: &str, value: f64, text: String, muted: bool) {
        let now = shell.now();
        let motion = shell.theme().motion("osd", "open", "osd");
        let mut fresh = false;
        if self.surface.is_none() {
            let mut ui = Ui::new(shell.theme().clone(), "Указатель")
                .root(
                    Group::row()
                        .inset(22.0, 0.0)
                        .gap(18.0)
                        .align(Align::Center)
                        .card(),
                )
                .transparent()
                .frame();
            ui.push(
                Label::new("label", label)
                    .style(TextStyle {
                        spacing: 0.22,
                        ..TextStyle::LABEL
                    })
                    .faint(),
            )
            .push(Meter::new("meter", value))
            .push(
                Label::new("value", &text)
                    .style(TextStyle::MONO.scale(1.077).weight(500.0))
                    .strong()
                    .reserve("100"),
            );
            ui.set_revealed(0.0);
            fresh = true;
            let (edges, margin) = match self.config.position {
                Position::Bottom => (
                    Edges {
                        bottom: true,
                        ..Edges::NONE
                    },
                    [0, 0, self.config.margin, 0],
                ),
                Position::Top => (
                    Edges {
                        top: true,
                        ..Edges::NONE
                    },
                    [self.config.margin, 0, 0, 0],
                ),
                Position::Center => (Edges::NONE, [0; 4]),
            };
            let spec = LayerSpec {
                namespace: "mercurius-osd".into(),
                level: Level::Overlay,
                edges,
                width: self.config.width,
                height: 52,
                exclusive: -1,
                margin,
                keyboard: KeyboardMode::None,
                output: None,
            };
            match shell.open(Spec::Layer(spec), ui) {
                Ok(id) => self.surface = Some(id),
                Err(e) => {
                    warn!("osd: {e:#}");
                    return;
                }
            }
        }
        let meter_motion = shell.theme().motion("meter", "move", "meter");
        let Some(ui) = self.surface.and_then(|id| shell.ui(id)) else {
            return;
        };
        if self.hiding || ui.revealed(now) < 1.0 {
            let rise = if self.config.position == Position::Top {
                -8.0
            } else {
                8.0
            };
            if fresh {
                ui.appear("osd", None, rise, &motion, now);
            } else {
                ui.reveal(1.0, rise, &motion, now);
            }
        }
        if let Some(l) = ui.get_mut::<Label>("label") {
            l.set_text(label);
        }
        if let Some(l) = ui.get_mut::<Label>("value") {
            l.set_text(text);
            l.set_muted(muted);
        }
        if let Some(m) = ui.get_mut::<Meter>("meter") {
            m.set(value, muted, &meter_motion, now);
        }
        self.hiding = false;
        self.shows += 1;
        let timeout = Duration::from_secs_f64(self.config.timeout.clamp(0.3, 10.0));
        shell.after(timeout, HIDE | self.shows);
    }
}

impl Program for Osd {
    fn start(&mut self, shell: &mut Shell) {
        for watch in self.layers.watch() {
            shell.watch(watch, CONFIG);
        }
        if let Err(e) = self.listen(shell) {
            warn!("{e:#}");
            shell.exit();
        }
    }

    fn response(&mut self, _: &mut Shell, _: SurfaceId, _: &str, _: Response) {}

    fn timer(&mut self, shell: &mut Shell, token: u64) {
        if token == HIDE | self.shows {
            let Some(id) = self.surface else { return };
            self.hiding = true;
            let now = shell.now();
            let motion = shell.theme().motion("osd", "close", "osd");
            if let Some(ui) = shell.ui(id) {
                ui.reveal(0.0, 0.0, &motion, now);
            }
            // `length` — с замедлением (`slowdown`): иначе закроется на полпути.
            shell.after(
                motion.length() + Duration::from_millis(16),
                GONE | self.shows,
            );
        } else if token == GONE | self.shows && self.hiding {
            if let Some(id) = self.surface.take() {
                shell.close(id);
            }
            self.hiding = false;
        }
    }

    fn closed(&mut self, shell: &mut Shell, surface: SurfaceId) {
        shell.close(surface);
        if self.surface == Some(surface) {
            self.surface = None;
            self.hiding = false;
        }
    }

    fn message(&mut self, shell: &mut Shell, message: Box<dyn Any + Send>) {
        let Ok(command) = message.downcast::<Command>() else {
            return;
        };
        if let Some((label, value, text, muted)) = command.run(&self.config) {
            self.show(shell, label, value, text, muted);
        }
    }

    fn watched(&mut self, _: &mut Shell, token: u64) {
        if token != CONFIG {
            return;
        }
        match self.layers.reload::<Config>() {
            Ok(None) => {}
            Ok(Some(config)) => {
                info!("osd: настройки перечитаны");
                self.config = config;
            }
            Err(e) => warn!("osd: настройки не перечитать: {e:#}"),
        }
    }
}

/// Шкала в волос: дорожка в точку, заполнение и засечка — чернилами
/// (бледнее, если звук выключен).
struct Meter {
    id: String,
    value: Tween,
    muted: bool,
}

impl Meter {
    fn new(id: &str, value: f64) -> Self {
        Self {
            id: id.into(),
            value: Tween::new(value),
            muted: false,
        }
    }

    fn set(&mut self, value: f64, muted: bool, motion: &transmutatio::Motion, now: Duration) {
        self.muted = muted;
        self.value.go(value.clamp(0.0, 1.0), motion, now);
    }
}

impl Widget for Meter {
    fn kind(&self) -> &'static str {
        "meter"
    }
    fn id(&self) -> &str {
        &self.id
    }
    fn measure(&mut self, _: &mut Cx) -> (f64, f64) {
        (80.0, 8.0)
    }
    fn grow(&self) -> Grow {
        Grow::X
    }
    fn paint(&mut self, cx: &mut Cx, painter: &mut Painter, rect: Rect) {
        let c = &cx.theme.colors;
        let y = rect.center().y.round();
        // Дорожка в точку (line-strong), заполнение в две, засечка — столбик.
        painter.fill(
            Rect::new(rect.x0, y - 0.5, rect.x1, y + 0.5),
            0.0,
            c.line_strong,
        );
        let v = self.value.value(cx.now).clamp(0.0, 1.0);
        let fill = if self.muted {
            c.text_faint
        } else {
            c.text_strong
        };
        let x = rect.x0 + rect.width() * v;
        painter.fill(Rect::new(rect.x0, y - 1.0, x, y + 1.0), 0.0, fill);
        // Засечка на конце: как стрелка прибора.
        let tick = x.clamp(rect.x0 + 0.5, rect.x1 - 0.5);
        painter.fill(
            Rect::new(tick - 0.5, y - 4.0, tick + 0.5, y + 4.0),
            0.0,
            fill,
        );
    }
    fn input(&mut self, _: &mut Cx, _: Rect, _: Input) -> Option<Response> {
        None
    }
    fn tracks_motion(&self) -> bool {
        false
    }
    fn animating(&mut self, now: Duration) -> bool {
        self.value.moving(now)
    }
    fn access(&self, rect: Rect) -> Node {
        let mut node = Node::new(Role::Meter);
        node.set_numeric_value(self.value.target() * 100.0);
        node.set_bounds(bounds(rect));
        node
    }
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_config_and_commands() {
        let config: Config = Layers::with_user(BUILTIN, PathBuf::from("/nonexistent"))
            .load()
            .unwrap();
        assert!(config.volume_step > 0 && config.timeout > 0.0);
        assert_eq!(Command::parse(&["volume", "up"]), Some(Command::VolumeUp));
        assert_eq!(
            Command::parse(&["brightness", "down"]),
            Some(Command::BrightnessDown)
        );
        assert_eq!(Command::parse(&["volume"]), None);
    }
}
