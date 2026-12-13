//! Конфиг в TOML. Встроенный (crates/alchemist/config.toml) читается первым, таблицы из
//! пользовательского целиком заменяют одноимённые встроенные.

use std::{
    collections::BTreeMap,
    env, fmt, fs,
    path::{Path, PathBuf},
    str::FromStr,
};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::{
    animation::AnimationConfig, idle::IdleConfig, ipc::IpcConfig, rules::RuleConfig,
    xwayland::XwaylandConfig,
};

pub const DEFAULT: &str = include_str!("../config.toml");

#[derive(Debug, Deserialize)]
pub struct Config {
    /// Какие собранные плагины загружать; `None` — все.
    pub plugins: Option<Vec<String>>,
    /// Кто рисует заголовки окон.
    #[serde(default)]
    pub decorations: Decorations,
    pub layout: LayoutConfig,
    pub input: InputConfig,
    /// Мониторы по имени разъёма (DP-3, HDMI-A-1). Для вложенного режима не нужны.
    #[serde(default)]
    pub outputs: BTreeMap<String, OutputConfig>,
    #[serde(default)]
    pub animations: AnimationConfig,
    #[serde(default)]
    pub idle: IdleConfig,
    #[serde(default)]
    pub xwayland: XwaylandConfig,
    #[serde(default)]
    pub rules: Vec<RuleConfig>,
    /// Команды при запуске, каждая через `sh -c`.
    #[serde(default)]
    pub autostart: Vec<String>,
    #[serde(default)]
    pub ipc: IpcConfig,
    pub binds: BTreeMap<String, String>,
    /// Остальные таблицы — настройки плагинов, по имени плагина.
    #[serde(flatten)]
    pub plugin_settings: toml::Table,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct LayoutConfig {
    pub default: String,
    #[serde(default)]
    pub cycle: Vec<String>,
    /// Номер стола (строкой, как ключ TOML) → макет.
    #[serde(default)]
    pub workspaces: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct InputConfig {
    pub modifier: Modifier,
    pub xkb_layout: String,
    pub xkb_variant: String,
    pub xkb_options: Option<String>,
    pub repeat_delay: i32,
    pub repeat_rate: i32,
    /// Фокус окну под курсором, без клика. Монитор в фокусе — всегда тот,
    /// что под курсором.
    pub focus_follows_mouse: bool,
    pub mouse: PointerConfig,
    pub touchpad: PointerConfig,
}

/// Настройки libinput для мышей или тачпадов. Чего нет — как решил libinput.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct PointerConfig {
    pub accel_profile: Option<AccelProfile>,
    /// От -1 (медленно) до 1 (быстро).
    pub accel_speed: Option<f64>,
    pub natural_scroll: Option<bool>,
    pub left_handed: Option<bool>,
    /// Нажатие обеими кнопками — средняя кнопка.
    pub middle_emulation: Option<bool>,
    /// Касание тачпада — щелчок.
    pub tap: Option<bool>,
    /// Тачпад молчит, пока печатаешь.
    pub disable_while_typing: Option<bool>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AccelProfile {
    /// Чем быстрее движение, тем дальше курсор.
    Adaptive,
    /// Без ускорения: для игр.
    Flat,
}

/// Кто рисует заголовок окна с кнопками.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Decorations {
    /// Никто: программы просят обойтись без своих заголовков (если умеют),
    /// окна в раскладке — чистые прямоугольники.
    #[default]
    None,
    /// Программа сама.
    Client,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self {
            modifier: Modifier::Auto,
            xkb_layout: "us".into(),
            xkb_variant: String::new(),
            xkb_options: None,
            repeat_delay: 300,
            repeat_rate: 30,
            focus_follows_mouse: true,
            mouse: PointerConfig::default(),
            touchpad: PointerConfig {
                tap: Some(true),
                natural_scroll: Some(true),
                ..PointerConfig::default()
            },
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputConfig {
    /// Режим; без него — тот, что монитор называет предпочтительным.
    pub mode: Option<ModeSpec>,
    /// Левый верхний угол в логических пикселях; без него — справа от
    /// остальных мониторов.
    pub position: Option<[i32; 2]>,
    #[serde(default = "one")]
    pub scale: f64,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            mode: None,
            position: None,
            scale: 1.0,
        }
    }
}

fn one() -> f64 {
    1.0
}

/// «1920x1080» или «1920x1080@59.94». Без частоты берётся самая высокая.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct ModeSpec {
    pub width: u16,
    pub height: u16,
    /// В миллигерцах, как у Wayland.
    pub refresh: Option<i32>,
}

impl FromStr for ModeSpec {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || format!("«{s}» — не режим: нужно ШИРИНАxВЫСОТА или ШИРИНАxВЫСОТА@ГЕРЦЫ");
        let (size, refresh) = match s.split_once('@') {
            Some((size, hz)) => {
                let hz: f64 = hz.parse().map_err(|_| bad())?;
                (size, Some((hz * 1000.0).round() as i32))
            }
            None => (s, None),
        };
        let (w, h) = size.split_once('x').ok_or_else(bad)?;
        Ok(Self {
            width: w.parse().map_err(|_| bad())?,
            height: h.parse().map_err(|_| bad())?,
            refresh,
        })
    }
}

impl TryFrom<String> for ModeSpec {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl fmt::Display for ModeSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.width, self.height)?;
        if let Some(r) = self.refresh {
            write!(f, "@{}", r as f64 / 1000.0)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Modifier {
    #[default]
    Auto,
    Super,
    Alt,
    Ctrl,
}

/// Читает конфиг. Возвращает и путь к пользовательскому, если он был.
pub fn load(explicit: Option<&Path>) -> Result<(Config, Option<PathBuf>)> {
    let path = match explicit {
        Some(path) => Some(path.to_path_buf()),
        None => user_path().filter(|p| p.exists()),
    };
    let Some(path) = path else {
        return Ok((merge(None).context("ошибка во встроенном конфиге")?, None));
    };
    let text =
        fs::read_to_string(&path).with_context(|| format!("не прочитать {}", path.display()))?;
    let config = merge(Some(&text)).with_context(|| format!("ошибка в {}", path.display()))?;
    Ok((config, Some(path)))
}

/// Встроенный конфиг, поверх него — таблицы пользовательского.
pub fn merge(user: Option<&str>) -> Result<Config> {
    let mut table: toml::Table = DEFAULT.parse()?;
    if let Some(text) = user {
        let user: toml::Table = text.parse()?;
        for (key, value) in user {
            table.insert(key, value);
        }
    }
    let config: Config = toml::Value::Table(table).try_into()?;
    if let Err(e) = config.animations.check() {
        bail!(e);
    }
    for (name, pointer) in [
        ("mouse", &config.input.mouse),
        ("touchpad", &config.input.touchpad),
    ] {
        if let Some(speed) = pointer.accel_speed
            && !(-1.0..=1.0).contains(&speed)
        {
            bail!("[input.{name}] accel-speed = {speed}: нужно от -1 до 1");
        }
    }
    for (name, output) in &config.outputs {
        if !(0.5..=4.0).contains(&output.scale) {
            bail!(
                "[outputs.{name}] scale = {}: нужно от 0.5 до 4",
                output.scale
            );
        }
    }
    Ok(config)
}

fn user_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("alchemist/config.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_parses() {
        let config = merge(None).unwrap();
        assert_eq!(config.layout.default, "scrolling");
        assert!(config.binds.contains_key("Mod+Return"));
        assert!(config.plugin_settings.is_empty());
    }

    #[test]
    fn user_table_replaces_default_table() {
        let config = merge(Some(
            "[layout]\ndefault = \"tiling\"\n\n[scrolling]\nwidth = 0.7\n",
        ))
        .unwrap();
        assert_eq!(config.layout.default, "tiling");
        // Таблица [layout] заменена целиком: столов из встроенной больше нет.
        assert!(config.layout.workspaces.is_empty());
        assert!(config.binds.contains_key("Mod+Q"));
        assert!(config.plugin_settings.contains_key("scrolling"));
    }

    #[test]
    fn outputs() {
        let config = merge(Some(
            "[outputs.DP-1]\nmode = \"1920x1080@59.94\"\n\n[outputs.HDMI-A-1]\nposition = [-1920, 0]\n",
        ))
        .unwrap();
        let dp = &config.outputs["DP-1"];
        assert_eq!(
            dp.mode,
            Some(ModeSpec {
                width: 1920,
                height: 1080,
                refresh: Some(59_940)
            })
        );
        assert_eq!(dp.scale, 1.0);
        assert_eq!(config.outputs["HDMI-A-1"].position, Some([-1920, 0]));
        assert!(merge(Some("[outputs.X]\nmode = \"2560-1440\"\n")).is_err());
        assert!(merge(Some("[outputs.X]\nscale = 9.0\n")).is_err());
        assert_eq!(
            "1920x1080".parse::<ModeSpec>().unwrap().to_string(),
            "1920x1080"
        );
    }

    #[test]
    fn animations() {
        use crate::animation::{Curve, Named, Slide};

        let config = merge(None).unwrap();
        assert!(config.animations.enabled);
        let config = merge(Some(
            "[animations]\ncurve = [0.05, 0.9, 0.1, 1.05]\nworkspace-slide = \"vertical\"\n",
        ))
        .unwrap();
        let a = &config.animations;
        assert_eq!(a.curve, Curve::Bezier([0.05, 0.9, 0.1, 1.05]));
        assert_eq!(a.workspace_slide, Slide::Vertical);
        // Чего нет в таблице — по умолчанию.
        assert_eq!(a.windows, 250);
        let config = merge(Some("[animations]\ncurve = \"ease-out-expo\"\n")).unwrap();
        assert_eq!(config.animations.curve, Curve::Named(Named::EaseOutExpo));
        assert!(merge(Some("[animations]\ncurve = \"bounce\"\n")).is_err());
        assert!(merge(Some("[animations]\nslowdown = 0\n")).is_err());
    }

    #[test]
    fn pointers_and_decorations() {
        let config = merge(None).unwrap();
        assert_eq!(config.decorations, Decorations::None);
        assert_eq!(config.input.touchpad.tap, Some(true));
        assert_eq!(config.input.mouse.accel_profile, None);
        let config = merge(Some(
            "decorations = \"client\"\n\n[input.mouse]\naccel-profile = \"flat\"\naccel-speed = -0.5\n",
        ))
        .unwrap();
        assert_eq!(config.decorations, Decorations::Client);
        assert_eq!(config.input.mouse.accel_profile, Some(AccelProfile::Flat));
        assert!(merge(Some("[input.mouse]\naccel-speed = 2\n")).is_err());
        assert!(merge(Some("[input.touchpad]\ntapp = true\n")).is_err());
    }

    #[test]
    fn autostart() {
        assert!(merge(None).unwrap().autostart.is_empty());
        let config = merge(Some("autostart = [\"waybar\", \"swaybg -i ~/a.png\"]\n")).unwrap();
        assert_eq!(config.autostart, ["waybar", "swaybg -i ~/a.png"]);
        assert!(merge(Some("autostart = \"waybar\"\n")).is_err());
    }

    #[test]
    fn typo_in_core_table_is_an_error() {
        assert!(merge(Some("[input]\nmodifer = \"alt\"\n")).is_err());
    }
}
