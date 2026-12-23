//! Обои: по поверхности на каждый монитор под всеми окнами. Рисунок
//! (`art`) — процедурный, из числа-зерна: круг трансмутации, планеты на
//! орбитах или «квадратура круга»; на каждом мониторе свой. Он медленно
//! движется, а кадров ровно столько, чтобы за кадр ничто не сдвигалось
//! больше чем на долю пикселя: глазом — непрерывно, процессору — несколько
//! кадров в секунду, и перерисовывается только круг. Или картинка PNG, или
//! просто цвет бумаги темы. Любой монитор можно настроить отдельно.

#[cfg(feature = "wallpaper-art")]
mod art;
mod picture;

use std::{collections::HashMap, path::PathBuf, sync::Arc, time::Duration};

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

use self::picture::{Fit, Picture};
use crate::clock;
#[cfg(feature = "wallpaper-art")]
use {
    self::art::{Art, SignParts, Sketch, Style},
    crate::sign::{Look, SignChoice},
};

/// Без рисунка его ключи только разбираются: конфиг не должен стать
/// ошибочным.
#[cfg(not(feature = "wallpaper-art"))]
type Style = serde::de::IgnoredAny;
#[cfg(not(feature = "wallpaper-art"))]
type SignChoice = serde::de::IgnoredAny;
#[cfg(not(feature = "wallpaper-art"))]
type Look = serde::de::IgnoredAny;

const BUILTIN: &str = include_str!("../../wallpaper.toml");

const CONFIG: u64 = 1;
const FRAME: u64 = 1 << 32;
/// Раз в минуту: не пора ли сменить дневной рисунок.
const DAY: u64 = 2 << 32;

/// На сколько пикселей самое большее сдвигается рисунок за кадр: меньше
/// трети пикселя глаз со сглаживанием видит как плавное движение.
#[cfg(feature = "wallpaper-art")]
const STEP: f64 = 0.3;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    kind: Mode,
    art: ArtConfig,
    #[cfg_attr(not(feature = "wallpaper-art"), allow(dead_code))]
    parts: Look,
    image: ImageConfig,
    /// Мониторы по имени (DP-1…) — что у них не так, как у всех.
    #[serde(default)]
    outputs: HashMap<String, OutputConfig>,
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
#[cfg_attr(not(feature = "wallpaper-art"), allow(dead_code))]
struct ArtConfig {
    seed: u64,
    style: Style,
    same_on_all: bool,
    position: f64,
    size: f64,
    caption: bool,
    sign: SignChoice,
    motto: bool,
    construction: bool,
    grain: bool,
    margin_note: bool,
    animate: bool,
    fps: f64,
    max_fps: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct ImageConfig {
    path: String,
    fit: Fit,
    gray: bool,
    dim: f64,
}

/// Свои настройки монитора: чего нет — как у всех.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
#[cfg_attr(not(feature = "wallpaper-art"), allow(dead_code))]
struct OutputConfig {
    kind: Option<Mode>,
    seed: Option<u64>,
    style: Option<Style>,
    position: Option<f64>,
    size: Option<f64>,
    caption: Option<bool>,
    sign: Option<SignChoice>,
    motto: Option<bool>,
    construction: Option<bool>,
    grain: Option<bool>,
    margin_note: Option<bool>,
    path: Option<String>,
    fit: Option<Fit>,
    gray: Option<bool>,
    dim: Option<f64>,
}

/// Что на мониторе.
enum Face {
    #[cfg(feature = "wallpaper-art")]
    Art(Box<Sketch>),
    Image(Picture),
}

/// Монитор и его поверхность.
struct Place {
    output: String,
    surface: SurfaceId,
    /// Рисунок: он движется, картинка и цвет — нет.
    moves: bool,
}

struct Wallpaper {
    config: Config,
    layers: Layers,
    places: Vec<Place>,
    /// Картинки по пути (и серые ли): на двух мониторах одна — читается раз.
    images: HashMap<(String, bool), Option<Arc<Pixmap>>>,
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
        places: Vec::new(),
        images: HashMap::new(),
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

#[cfg(feature = "wallpaper-art")]
/// FNV-1a: из имени монитора — число, чтобы рисунки мониторов различались,
/// но каждый день на том же мониторе были те же.
fn name_hash(name: &str) -> u64 {
    name.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

impl Wallpaper {
    fn today() -> (i32, u32, u32) {
        let t = clock::now();
        (t.year, t.month, t.day)
    }

    fn output(&self, name: &str) -> OutputConfig {
        self.config.outputs.get(name).cloned().unwrap_or_default()
    }

    fn face(&mut self, name: &str) -> Option<Face> {
        let o = self.output(name);
        let c = &self.config;
        match o.kind.unwrap_or(c.kind) {
            Mode::Plain => return None,
            Mode::Image => {
                let path = o.path.clone().unwrap_or_else(|| c.image.path.clone());
                let gray = o.gray.unwrap_or(c.image.gray);
                let fit = o.fit.unwrap_or(c.image.fit);
                let dim = o.dim.unwrap_or(c.image.dim).clamp(0.0, 1.0);
                if path.is_empty() {
                    warn!("обои на {name}: kind = \"image\", а путь пуст");
                } else if let Some(pixmap) = self.image(&path, gray) {
                    return Some(Face::Image(Picture { pixmap, fit, dim }));
                }
            }
            Mode::Art => {}
        }
        #[cfg(feature = "wallpaper-art")]
        return Some(Face::Art(Box::new(self.sketch(name, &o))));
        #[cfg(not(feature = "wallpaper-art"))]
        {
            warn!("обои на {name}: рисунка нет в сборке (wallpaper-art) — просто цвет");
            None
        }
    }

    #[cfg(feature = "wallpaper-art")]
    fn sketch(&self, name: &str, o: &OutputConfig) -> Sketch {
        let c = &self.config;
        let (year, month, day) = self.day;
        let seed = match (o.seed, c.art.seed) {
            (Some(seed), _) => seed,
            // Зерно дня: новое в полночь.
            (None, 0) => (year as u64) * 10_000 + u64::from(month) * 100 + u64::from(day),
            (None, seed) => seed,
        };
        let seed = if o.seed.is_none() && !c.art.same_on_all {
            seed ^ name_hash(name)
        } else {
            seed
        };
        Sketch {
            seed,
            style: o.style.unwrap_or(c.art.style),
            position: o.position.unwrap_or(c.art.position),
            size: o.size.unwrap_or(c.art.size),
            caption: o.caption.unwrap_or(c.art.caption),
            sign: o.sign.unwrap_or(c.art.sign),
            parts: SignParts {
                motto: o.motto.unwrap_or(c.art.motto),
                construction: o.construction.unwrap_or(c.art.construction),
                grain: o.grain.unwrap_or(c.art.grain),
                margin_note: o.margin_note.unwrap_or(c.art.margin_note),
            },
            look: c.parts.clone(),
            date: art::roman_date(day, month, year),
        }
    }

    fn image(&mut self, path: &str, gray: bool) -> Option<Arc<Pixmap>> {
        self.images
            .entry((path.to_string(), gray))
            .or_insert_with(|| match load_png(path, gray) {
                Ok(pixmap) => Some(Arc::new(pixmap)),
                Err(e) => {
                    warn!("{e:#}");
                    None
                }
            })
            .clone()
    }

    fn animated(&self) -> bool {
        self.config.art.animate && self.places.iter().any(|p| p.moves)
    }

    /// Обои монитора и движутся ли они.
    fn build(&mut self, shell: &Shell, name: &str) -> (Ui, bool) {
        let mut ui =
            Ui::new(shell.theme().clone(), "Обои").root(Group::column().padding(0.0).gap(0.0));
        let moves = match self.face(name) {
            #[cfg(feature = "wallpaper-art")]
            Some(Face::Art(sketch)) => {
                let mut art = Art::new("art", *sketch);
                art.clock = self.config.art.animate.then(|| shell.now());
                ui.push(art);
                true
            }
            Some(Face::Image(picture)) => {
                ui.push(picture);
                false
            }
            None => false,
        };
        (ui, moves)
    }

    fn sync(&mut self, shell: &mut Shell) {
        let outputs: Vec<String> = shell.outputs().into_iter().map(|o| o.name).collect();
        self.places.retain(|p| {
            let keep = outputs.contains(&p.output);
            if !keep {
                shell.close(p.surface);
            }
            keep
        });
        for name in outputs {
            if self.places.iter().any(|p| p.output == name) {
                continue;
            }
            let (ui, moves) = self.build(shell, &name);
            let spec = LayerSpec::wallpaper("mercurius-wallpaper").on(Some(name.clone()));
            match shell.open(Spec::Layer(spec), ui) {
                Ok(surface) => {
                    info!("обои на {name}");
                    self.places.push(Place {
                        output: name,
                        surface,
                        moves,
                    });
                }
                Err(e) => warn!("обои на {name}: {e:#}"),
            }
        }
    }

    fn rebuild(&mut self, shell: &mut Shell) {
        for place in self.places.drain(..) {
            shell.close(place.surface);
        }
        self.images.clear();
        self.sync(shell);
        self.frames += 1;
        if self.animated() {
            // Первый кадр — скоро: после него известно, как быстро рисунок
            // движется, и дальше частота своя.
            shell.after(Duration::from_millis(500), FRAME | self.frames);
        }
    }

    #[cfg(feature = "wallpaper-art")]
    /// Перерисовать круги и завести следующий кадр: через столько, чтобы
    /// самая быстрая точка сдвинулась на [`STEP`] пикселя.
    fn frame(&mut self, shell: &mut Shell) {
        let mut fastest: f64 = 0.0;
        for id in self.places.iter().filter(|p| p.moves).map(|p| p.surface) {
            let motion = shell
                .peek(id)
                .and_then(|ui| ui.get_mut::<Art>("art"))
                .and_then(|art| art.motion());
            match motion {
                Some((disc, speed)) => {
                    fastest = fastest.max(speed);
                    shell.redraw_region(id, disc);
                }
                // Ещё ни разу не нарисован — целиком.
                None => {
                    let _ = shell.ui(id);
                }
            }
        }
        let a = &self.config.art;
        let fps = if a.fps > 0.0 { a.fps } else { fastest / STEP }
            .clamp(0.5, a.max_fps.clamp(1.0, 120.0));
        shell.after(Duration::from_secs_f64(1.0 / fps), FRAME | self.frames);
    }
}

impl Program for Wallpaper {
    fn start(&mut self, shell: &mut Shell) {
        for watch in self.layers.watch() {
            shell.watch(watch, CONFIG);
        }
        self.day = Self::today();
        self.rebuild(shell);
        shell.after(Duration::from_secs(60), DAY);
    }

    fn response(&mut self, _: &mut Shell, _: SurfaceId, _: &str, _: Response) {}

    fn outputs_changed(&mut self, shell: &mut Shell) {
        let had = self.animated();
        self.sync(shell);
        if !had && self.animated() {
            self.frames += 1;
            shell.after(Duration::from_millis(500), FRAME | self.frames);
        }
    }

    fn closed(&mut self, shell: &mut Shell, surface: SurfaceId) {
        shell.close(surface);
        self.places.retain(|p| p.surface != surface);
    }

    fn timer(&mut self, shell: &mut Shell, token: u64) {
        #[cfg(feature = "wallpaper-art")]
        if token == FRAME | self.frames {
            self.frame(shell);
            return;
        }
        if token == DAY {
            let today = Self::today();
            if today != self.day {
                self.day = today;
                #[cfg(feature = "wallpaper-art")]
                for place in self.places.iter().filter(|p| p.moves) {
                    let sketch = self.sketch(&place.output, &self.output(&place.output));
                    let ui = shell.ui(place.surface);
                    if let Some(art) = ui.and_then(|ui| ui.get_mut::<Art>("art")) {
                        art.set_sketch(sketch);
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
        match self.layers.reload::<Config>() {
            Ok(None) => {}
            Ok(Some(config)) => {
                info!("обои: настройки перечитаны");
                self.config = config;
                self.rebuild(shell);
            }
            Err(e) => warn!("обои: настройки не перечитать: {e:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "wallpaper-art")]
    #[test]
    fn builtin_config_parses() {
        let config: Config = Layers::with_user(BUILTIN, PathBuf::from("/nonexistent"))
            .load()
            .unwrap();
        assert_eq!(config.kind, Mode::Art);
        assert_eq!(config.art.fps, 0.0, "по умолчанию — частота от скорости");
        assert!(config.art.max_fps >= 10.0);
        // Новый вид по умолчанию, все части включены.
        assert_eq!(config.art.style, Style::Sign);
        assert_eq!(config.art.sign, SignChoice::Sulfur);
        assert!(config.art.motto && config.art.construction);
        assert!(config.art.grain && config.art.margin_note);
    }

    #[cfg(feature = "wallpaper-art")]
    #[test]
    fn sign_keys_per_output() {
        let user = std::env::temp_dir().join(format!("mercurius-wps-{}.toml", std::process::id()));
        std::fs::write(
            &user,
            "[art]\nsign = \"auto\"\ngrain = false\n[outputs.DP-1]\nsign = \"salt\"\nmotto = false\nmargin-note = false\n",
        )
        .unwrap();
        let config: Config = Layers::with_user(BUILTIN, user.clone()).load().unwrap();
        std::fs::remove_file(&user).unwrap();
        assert_eq!(config.art.sign, SignChoice::Auto);
        assert!(!config.art.grain && config.art.construction);
        let o = &config.outputs["DP-1"];
        assert_eq!(o.sign, Some(SignChoice::Salt));
        assert_eq!(
            (o.motto, o.margin_note, o.grain),
            (Some(false), Some(false), None)
        );
    }

    #[cfg(feature = "wallpaper-art")]
    #[test]
    fn outputs_differ_unless_asked() {
        assert_ne!(name_hash("DP-1"), name_hash("HDMI-A-1"));
        let user = std::env::temp_dir().join(format!("mercurius-wp-{}.toml", std::process::id()));
        std::fs::write(
            &user,
            "[outputs.DP-1]\nkind = \"plain\"\n[outputs.HDMI-A-1]\nstyle = \"orrery\"\nseed = 5\n",
        )
        .unwrap();
        let config: Config = Layers::with_user(BUILTIN, user.clone()).load().unwrap();
        std::fs::remove_file(&user).unwrap();
        let mut w = Wallpaper {
            config,
            layers: Layers::with_user(BUILTIN, PathBuf::from("/nonexistent")),
            places: Vec::new(),
            images: HashMap::new(),
            day: (2026, 12, 15),
            frames: 0,
        };
        assert!(w.face("DP-1").is_none());
        let sketch = |w: &mut Wallpaper, name: &str| match w.face(name) {
            Some(Face::Art(sketch)) => *sketch,
            _ => panic!("{name}: не рисунок"),
        };
        let Sketch { seed, style, .. } = sketch(&mut w, "HDMI-A-1");
        assert_eq!((seed, style), (5, Style::Orrery));
        let (a, b) = (sketch(&mut w, "DP-2").seed, sketch(&mut w, "DP-3").seed);
        assert_ne!(a, b);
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
