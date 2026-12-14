//! Тема: цвета, шрифт, формы и анимации. Одна на все программы, и
//! меняется на ходу: см. [`ThemeSource`].

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Deserializer};
use tracing::{debug, warn};
use transmutatio::{Motion, MotionConfig};

const DEFAULT: &str = include_str!("../theme.toml");

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Theme {
    pub colors: Colors,
    pub font: Font,
    pub shape: Shape,
    pub icons: IconTheme,
    /// Анимации по слоям: `default`, вид, вид.что, `#id`, `#id.что`.
    pub motion: BTreeMap<String, MotionConfig>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Colors {
    pub background: Rgba,
    pub surface: Rgba,
    pub surface_hover: Rgba,
    pub surface_pressed: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub accent_text: Rgba,
    pub focus: Rgba,
    pub selection: Rgba,
    pub card: Rgba,
    pub separator: Rgba,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Font {
    pub family: String,
    pub size: f32,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct IconTheme {
    /// Тема значков freedesktop: Adwaita, Papirus…
    pub theme: String,
    /// Размер значка в логических точках.
    pub size: f64,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Shape {
    pub radius: f64,
    pub padding: f64,
    pub spacing: f64,
}

impl Default for Theme {
    fn default() -> Self {
        Self::parse(None).expect("встроенная тема разбирается всегда")
    }
}

impl Theme {
    /// Встроенная тема, поверх — `user`: таблицы сливаются вглубь, так что
    /// хватает одного поменянного цвета.
    pub fn parse(user: Option<&str>) -> Result<Self> {
        let mut table: toml::Table = toml::from_str(DEFAULT)?;
        if let Some(user) = user {
            merge(&mut table, toml::from_str(user)?);
        }
        Self::from_table(table)
    }

    fn from_table(table: toml::Table) -> Result<Self> {
        let theme: Self = toml::Value::Table(table).try_into()?;
        for (name, layer) in &theme.motion {
            if let Err(e) = layer.check() {
                bail!("[motion.\"{name}\"] {e}");
            }
        }
        Ok(theme)
    }

    /// Анимация `what` у виджета вида `kind` с именем `id`. Слои:
    /// `default` → `kind` → `kind.what` → `#id` → `#id.what`.
    pub fn motion(&self, kind: &str, what: &str, id: &str) -> Motion {
        let names = [
            "default".to_string(),
            kind.to_string(),
            format!("{kind}.{what}"),
            format!("#{id}"),
            format!("#{id}.{what}"),
        ];
        Motion::default().with(names.iter().filter_map(|n| self.motion.get(n)))
    }
}

/// Откуда берётся тема и за чем следить, чтобы менять её на ходу. Слои,
/// каждый поверх предыдущего:
/// 1. встроенная (theme.toml в исходниках);
/// 2. системная: `mercurius/theme.toml` в `$XDG_CONFIG_DIRS`, обычно
///    `/etc/xdg` (в NixOS её собирает `custom.mercurius.settings`);
/// 3. своя: `~/.config/mercurius/theme.toml` или `--theme ПУТЬ`;
/// 4. выбор из интерфейса — Соль (`sal/mercurius.nix`).
///
/// Сломанный слой пропускается с предупреждением, остальные действуют.
/// Только `--theme` обязан быть: его попросили явно.
pub struct ThemeSource {
    /// Главная папка — последней: она ложится сверху.
    system: Vec<PathBuf>,
    user: Option<PathBuf>,
    explicit: bool,
    sal: Option<sal::Values>,
}

impl ThemeSource {
    pub fn new(explicit: Option<PathBuf>) -> Self {
        let dirs = (std::env::var("XDG_CONFIG_DIRS").ok())
            .filter(|dirs| !dirs.is_empty())
            .unwrap_or_else(|| "/etc/xdg".into());
        let mut system = Vec::new();
        for dir in dirs.split(':').rev().filter(|dir| dir.starts_with('/')) {
            let path = Path::new(dir).join("mercurius/theme.toml");
            if !system.contains(&path) {
                system.push(path);
            }
        }
        let sal = sal::Values::open("mercurius")
            .inspect_err(|e| warn!("Соль: {e}"))
            .ok();
        Self {
            system,
            explicit: explicit.is_some(),
            user: explicit.or_else(user_theme),
            sal,
        }
    }

    /// Тема из всех слоёв.
    pub fn load(&self) -> Result<Theme> {
        let mut table: toml::Table = toml::from_str(DEFAULT).context("встроенная тема")?;
        for path in &self.system {
            layer(&mut table, &path.display().to_string(), read_toml(path));
        }
        if let Some(path) = &self.user {
            let name = path.display().to_string();
            if self.explicit {
                let over = (read_toml(path)?).ok_or_else(|| anyhow!("темы {name} нет"))?;
                let mut next = table.clone();
                merge(&mut next, over);
                Theme::from_table(next.clone()).with_context(|| format!("тема {name}"))?;
                table = next;
            } else {
                layer(&mut table, &name, read_toml(path));
            }
        }
        if let Some(values) = &self.sal {
            let over = values
                .all()
                .map_err(anyhow::Error::from)
                .map(|v| match to_toml(&v) {
                    Some(toml::Value::Table(over)) => Some(over),
                    _ => None,
                });
            layer(&mut table, &values.path().display().to_string(), over);
        }
        Theme::from_table(table)
    }

    /// За чем следить: файлы всех слоёв и, в NixOS, смена системы — после
    /// `rebuild switch` файл в /etc/xdg прежний, а за ним уже новый.
    pub fn watch(&self) -> Vec<sal::Watch> {
        let mut watches = Vec::new();
        let mut add = |what: &Path, watch: Result<sal::Watch>| match watch {
            Ok(watch) => watches.push(watch),
            Err(e) => debug!("тема: не следить за {}: {e:#}", what.display()),
        };
        for path in self.system.iter().chain(&self.user) {
            add(path, sal::Watch::file(path).map_err(Into::into));
        }
        let system = Path::new("/run/current-system");
        if system.exists() {
            add(system, sal::Watch::file(system).map_err(Into::into));
        }
        if let Some(values) = &self.sal {
            add(&values.path(), values.watch().map_err(Into::into));
        }
        watches
    }
}

fn user_theme() -> Option<PathBuf> {
    let dir = (std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .filter(|dir| dir.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(dir.join("mercurius/theme.toml"))
}

/// Таблица из файла; `None` — файла нет.
fn read_toml(path: &Path) -> Result<Option<toml::Table>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(toml::from_str(&text)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Кладёт слой поверх, если с ним тема разбирается; иначе пропускает.
fn layer(table: &mut toml::Table, name: &str, over: Result<Option<toml::Table>>) {
    let over = match over {
        Ok(Some(over)) => over,
        Ok(None) => return,
        Err(e) => {
            warn!("тема: {name} пропущен: {e:#}");
            return;
        }
    };
    let mut next = table.clone();
    merge(&mut next, over);
    match Theme::from_table(next.clone()) {
        Ok(_) => *table = next,
        Err(e) => warn!("тема: {name} пропущен: {e:#}"),
    }
}

/// Значения Соли — в TOML. `null` в TOML нет: такой ключ просто не задан.
fn to_toml(value: &sal::Value) -> Option<toml::Value> {
    use sal::Value as J;
    Some(match value {
        J::Null => return None,
        J::Bool(b) => toml::Value::Boolean(*b),
        J::Number(n) => match n.as_i64() {
            Some(i) => toml::Value::Integer(i),
            None => toml::Value::Float(n.as_f64()?),
        },
        J::String(s) => toml::Value::String(s.clone()),
        J::Array(items) => toml::Value::Array(items.iter().filter_map(to_toml).collect()),
        J::Object(map) => toml::Value::Table(
            map.iter()
                .filter_map(|(k, v)| Some((k.clone(), to_toml(v)?)))
                .collect(),
        ),
    })
}

fn merge(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(base)), toml::Value::Table(over)) => merge(base, over),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Цвет sRGB с прозрачностью, в конфиге — "#rrggbb" или "#rrggbbaa".
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgba(pub [u8; 4]);

impl Rgba {
    pub fn parse(s: &str) -> Option<Self> {
        let hex = s.strip_prefix('#')?;
        let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
        match hex.len() {
            6 => Some(Self([byte(0)?, byte(2)?, byte(4)?, 255])),
            8 => Some(Self([byte(0)?, byte(2)?, byte(4)?, byte(6)?])),
            _ => None,
        }
    }

    /// Между `self` и `other`: `t` = 0 — свой, 1 — чужой.
    /// Прозрачнее: `t` = 1 — как есть, 0 — совсем не видно.
    pub fn fade(self, t: f64) -> Self {
        let mut c = self;
        c.0[3] = (f64::from(c.0[3]) * t.clamp(0.0, 1.0)).round() as u8;
        c
    }

    pub fn mix(self, other: Self, t: f64) -> Self {
        let t = t.clamp(0.0, 1.0);
        let mut out = [0; 4];
        for (i, o) in out.iter_mut().enumerate() {
            let (a, b) = (f64::from(self.0[i]), f64::from(other.0[i]));
            *o = (a + (b - a) * t).round() as u8;
        }
        Self(out)
    }

    pub fn color(self) -> vello_cpu::peniko::Color {
        let [r, g, b, a] = self.0;
        vello_cpu::peniko::Color::from_rgba8(r, g, b, a)
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!("«{s}» — не цвет: нужно #rrggbb или #rrggbbaa"))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn default_theme_parses() {
        let theme = Theme::default();
        assert_eq!(theme.colors.text, Rgba::parse("#e8e6e3").unwrap());
    }

    #[test]
    fn user_theme_changes_only_what_it_sets() {
        let theme = Theme::parse(Some("[colors]\naccent = \"#ff0000\"\n")).unwrap();
        assert_eq!(theme.colors.accent, Rgba([255, 0, 0, 255]));
        assert_eq!(theme.colors.text, Theme::default().colors.text);
        assert!(Theme::parse(Some("[colors]\naccent = \"red\"\n")).is_err());
        assert!(Theme::parse(Some("[shape]\nradios = 1.0\n")).is_err());
    }

    /// Свои папки для слоёв: система, свой файл, Соль.
    fn source(name: &str) -> (PathBuf, ThemeSource) {
        let dir =
            std::env::temp_dir().join(format!("mercurius-theme-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("xdg/mercurius")).unwrap();
        let source = ThemeSource {
            system: vec![dir.join("xdg/mercurius/theme.toml")],
            user: Some(dir.join("user.toml")),
            explicit: false,
            sal: Some(sal::Values::in_dir("mercurius", dir.join("sal")).unwrap()),
        };
        (dir, source)
    }

    #[test]
    fn layers_go_system_user_sal() {
        let (dir, source) = source("layers");
        let red = Rgba([255, 0, 0, 255]);
        std::fs::write(
            dir.join("xdg/mercurius/theme.toml"),
            "[colors]\naccent = \"#00ff00\"\ntext = \"#ff0000\"\n[font]\nsize = 15.0\n",
        )
        .unwrap();
        std::fs::write(dir.join("user.toml"), "[colors]\naccent = \"#0000ff\"\n").unwrap();
        let theme = source.load().unwrap();
        assert_eq!(
            theme.colors.accent,
            Rgba([0, 0, 255, 255]),
            "свой поверх системной"
        );
        assert_eq!(theme.colors.text, red, "остальное системной — на месте");

        let values = source.sal.as_ref().unwrap();
        values.set("colors.accent", "#7aa2f7").unwrap();
        values.set("font.size", &17).unwrap();
        values.set("motion.default.enabled", &false).unwrap();
        let theme = source.load().unwrap();
        assert_eq!(
            theme.colors.accent,
            Rgba::parse("#7aa2f7").unwrap(),
            "Соль сверху"
        );
        assert_eq!(theme.font.size, 17.0, "целое из Соли годится для дробного");
        assert!(!theme.motion("button", "hover", "ok").enabled);
        assert_eq!(theme.colors.text, red);

        // Сломанный слой пропущен, остальные действуют.
        values.set("colors.accent", "не цвет").unwrap();
        std::fs::write(dir.join("user.toml"), "[colors\n").unwrap();
        let theme = source.load().unwrap();
        assert_eq!(theme.colors.accent, Rgba([0, 255, 0, 255]));
        assert_eq!(theme.colors.text, red);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explicit_theme_must_be_there() {
        let (dir, mut source) = source("explicit");
        source.explicit = true;
        assert!(source.load().is_err(), "--theme без файла");
        std::fs::write(dir.join("user.toml"), "[shape]\nradios = 1.0\n").unwrap();
        assert!(source.load().is_err(), "--theme с ошибкой");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watch_sees_sal_changes() {
        let (dir, source) = source("watch");
        let watches = source.watch();
        assert!(!watches.is_empty());
        let values = source.sal.as_ref().unwrap();
        values.set("colors.accent", "#7aa2f7").unwrap();
        assert!(watches.iter().any(|w| w.changed().unwrap()));
        std::fs::write(dir.join("xdg/mercurius/theme.toml"), "").unwrap();
        assert!(watches.iter().any(|w| w.changed().unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn motion_layers_go_down_to_one_widget() {
        let theme = Theme::parse(Some(
            "[motion.button]\nduration = 300\n\n[motion.\"#ok.hover\"]\nenabled = false\n",
        ))
        .unwrap();
        let other = theme.motion("button", "hover", "cancel");
        assert_eq!(other.duration, Duration::from_millis(300));
        assert!(other.enabled);
        assert!(!theme.motion("button", "hover", "ok").enabled);
        assert!(theme.motion("button", "press", "ok").enabled);
        assert_eq!(
            theme.motion("slider", "move", "volume").duration,
            Duration::from_millis(180)
        );
    }
}
