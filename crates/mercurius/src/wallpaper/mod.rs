//! Обои: по поверхности на каждый монитор под всеми окнами. Рисунок
//! (`art`) — круг трансмутации из числа-зерна, по желанию медленно
//! вращается: несколько кадров в секунду по таймеру, а не с частотой
//! монитора. Или картинка PNG, или просто цвет бумаги темы.

mod art;

use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};
use mercurius::{
    config::Layers,
    layout::Group,
    shell::{LayerSpec, Program, Shell, Spec, SurfaceId, run},
    theme::ThemeSource,
    ui::Ui,
    widget::Response,
};
use serde::Deserialize;
use tracing::{info, warn};
use vello_cpu::Pixmap;

use self::art::{Art, Fit, Kind};
use crate::clock;

const BUILTIN: &str = include_str!("../../wallpaper.toml");

const CONFIG: u64 = 1;
const FRAME: u64 = 1 << 32;
/// Раз в минуту: не пора ли сменить дневной рисунок.
const DAY: u64 = 2 << 32;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    kind: Mode,
    art: ArtConfig,
    image: ImageConfig,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    Art,
    Image,
    Plain,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct ArtConfig {
    seed: u64,
    position: f64,
    size: f64,
    caption: bool,
    animate: bool,
    fps: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct ImageConfig {
    path: String,
    fit: Fit,
    gray: bool,
    dim: f64,
}

struct Wallpaper {
    config: Config,
    layers: Layers,
    surfaces: Vec<(String, SurfaceId)>,
    image: Option<Arc<Pixmap>>,
    /// Какой день нарисован (для seed = 0).
    day: (i32, u32, u32),
    /// Номер очереди кадров: перечитали настройки — старая очередь гаснет.
    frames: u64,
}

pub fn main(args: &[String], theme_path: Option<PathBuf>) -> Result<()> {
    if let Some(other) = args.first() {
        bail!("обои: непонятный аргумент «{other}»; см. mercurius --help");
    }
    let source = ThemeSource::new(theme_path);
    let theme = source.load()?;
    let layers = Layers::new("wallpaper.toml", BUILTIN);
    let config: Config = layers.load()?;
    let wallpaper = Wallpaper {
        config,
        layers,
        surfaces: Vec::new(),
        image: None,
        day: (0, 0, 0),
        frames: 0,
    };
    run(wallpaper, theme, Some(source))
}

/// `~/…` — от домашней папки.
fn expand(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(path),
    }
}

fn load_png(path: &str, gray: bool) -> Result<Pixmap> {
    let path = expand(path);
    let file = std::fs::File::open(&path).with_context(|| format!("обои {}", path.display()))?;
    let mut pixmap = Pixmap::from_png(std::io::BufReader::new(file))
        .with_context(|| format!("обои {} (нужен PNG)", path.display()))?;
    if gray {
        for px in pixmap.data_as_u8_slice_mut().chunks_exact_mut(4) {
            let y =
                (0.2126 * f64::from(px[0]) + 0.7152 * f64::from(px[1]) + 0.0722 * f64::from(px[2]))
                    .round() as u8;
            px[..3].fill(y);
        }
    }
    Ok(pixmap)
}

impl Wallpaper {
    fn today() -> (i32, u32, u32) {
        let t = clock::now();
        (t.year, t.month, t.day)
    }

    fn kind(&self) -> Kind {
        let c = &self.config;
        if c.kind == Mode::Image
            && let Some(pixmap) = &self.image
        {
            return Kind::Image {
                pixmap: pixmap.clone(),
                fit: c.image.fit,
                dim: c.image.dim.clamp(0.0, 1.0),
            };
        }
        let (year, month, day) = self.day;
        // Зерно дня: одно на все мониторы, новое в полночь.
        let seed = if c.art.seed == 0 {
            (year as u64) * 10_000 + u64::from(month) * 100 + u64::from(day)
        } else {
            c.art.seed
        };
        Kind::Art {
            seed,
            position: c.art.position,
            size: c.art.size,
            caption: c.art.caption,
            date: art::roman_date(day, month, year),
        }
    }

    fn animated(&self) -> bool {
        self.config.kind == Mode::Art && self.config.art.animate && self.config.art.fps > 0.0
    }

    fn load_image(&mut self) {
        self.image = None;
        let c = &self.config.image;
        if self.config.kind != Mode::Image {
            return;
        }
        if c.path.is_empty() {
            warn!("обои: kind = \"image\", а [image] path пуст — рисую art");
            return;
        }
        match load_png(&c.path, c.gray) {
            Ok(pixmap) => self.image = Some(Arc::new(pixmap)),
            Err(e) => warn!("{e:#} — рисую art"),
        }
    }

    fn build(&self, shell: &Shell) -> Ui {
        let mut ui =
            Ui::new(shell.theme().clone(), "Обои").root(Group::column().padding(0.0).gap(0.0));
        if self.config.kind != Mode::Plain {
            let mut art = Art::new("art", self.kind());
            art.clock = self.animated().then(|| shell.now());
            ui.push(art);
        }
        ui
    }

    fn sync(&mut self, shell: &mut Shell) {
        let outputs: Vec<String> = shell.outputs().into_iter().map(|o| o.name).collect();
        self.surfaces.retain(|(name, id)| {
            let keep = outputs.contains(name);
            if !keep {
                shell.close(*id);
            }
            keep
        });
        for name in outputs {
            if self.surfaces.iter().any(|(n, _)| *n == name) {
                continue;
            }
            let ui = self.build(shell);
            let spec = LayerSpec::wallpaper("mercurius-wallpaper").on(Some(name.clone()));
            match shell.open(Spec::Layer(spec), ui) {
                Ok(id) => {
                    info!("обои на {name}");
                    self.surfaces.push((name, id));
                }
                Err(e) => warn!("обои на {name}: {e:#}"),
            }
        }
    }

    fn rebuild(&mut self, shell: &mut Shell) {
        for (_, id) in self.surfaces.drain(..) {
            shell.close(id);
        }
        self.sync(shell);
        self.frames += 1;
        if self.animated() {
            self.next_frame(shell);
        }
    }

    fn next_frame(&mut self, shell: &mut Shell) {
        let fps = self.config.art.fps.clamp(0.2, 30.0);
        shell.after(Duration::from_secs_f64(1.0 / fps), FRAME | self.frames);
    }
}

impl Program for Wallpaper {
    fn start(&mut self, shell: &mut Shell) {
        for watch in self.layers.watch() {
            shell.watch(watch, CONFIG);
        }
        self.day = Self::today();
        self.load_image();
        self.rebuild(shell);
        shell.after(Duration::from_secs(60), DAY);
    }

    fn response(&mut self, _: &mut Shell, _: SurfaceId, _: &str, _: Response) {}

    fn outputs_changed(&mut self, shell: &mut Shell) {
        self.sync(shell);
    }

    fn closed(&mut self, shell: &mut Shell, surface: SurfaceId) {
        shell.close(surface);
        self.surfaces.retain(|(_, id)| *id != surface);
    }

    fn timer(&mut self, shell: &mut Shell, token: u64) {
        if token == FRAME | self.frames {
            for (_, id) in &self.surfaces {
                // Тронуть — значит перерисовать: повороты считаются от времени.
                let _ = shell.ui(*id);
            }
            self.next_frame(shell);
        } else if token == DAY {
            let today = Self::today();
            if today != self.day {
                self.day = today;
                if self.config.art.seed == 0 && self.config.kind == Mode::Art {
                    let kind = self.kind();
                    let ids: Vec<SurfaceId> = self.surfaces.iter().map(|(_, id)| *id).collect();
                    for id in ids {
                        if let Some(art) = shell.ui(id).and_then(|ui| ui.get_mut::<Art>("art")) {
                            art.set_kind(kind.clone());
                        }
                    }
                }
            }
            shell.after(Duration::from_secs(60), DAY);
        }
    }

    fn watched(&mut self, shell: &mut Shell, token: u64) {
        if token != CONFIG {
            return;
        }
        match self.layers.load::<Config>() {
            Ok(config) => {
                info!("обои: настройки перечитаны");
                self.config = config;
                self.load_image();
                self.rebuild(shell);
            }
            Err(e) => warn!("обои: настройки не перечитать: {e:#}"),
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
        assert_eq!(config.kind, Mode::Art);
        assert!(config.art.fps > 0.0 && config.art.fps <= 10.0);
    }

    #[test]
    fn home_is_expanded() {
        let home = std::env::var("HOME").unwrap_or_default();
        if !home.is_empty() {
            assert_eq!(expand("~/a.png"), PathBuf::from(&home).join("a.png"));
        }
        assert_eq!(expand("/x.png"), PathBuf::from("/x.png"));
    }
}
