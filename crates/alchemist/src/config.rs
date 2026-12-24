//! Конфиг в TOML, слоями; каждый следующий главнее:
//!
//! 1. встроенный (crates/alchemist/config.toml);
//! 2. системный: `$XDG_CONFIG_DIRS/alchemist/config.toml`, обычно
//!    `/etc/xdg/…`; в NixOS его собирает `custom.alchemist.settings`;
//! 3. свой: `~/.config/alchemist/config.toml` или `--config`;
//! 4. выбор из интерфейса — Соль, `sal/alchemist.nix` (см. crates/sal).
//!
//! Файлы кладутся таблицами: таблица следующего заменяет одноимённую
//! целиком — так можно убрать встроенное сочетание. Соль кладётся по ключам:
//! она меняет отдельные значения и не трогает закреплённое в Nix.

use std::{
    collections::BTreeMap,
    env, fmt, fs, io,
    path::{Path, PathBuf},
    str::FromStr,
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use crate::{
    animation::AnimationConfig,
    ipc::IpcConfig,
    permissions::PermissionsConfig,
    rules::{RuleConfig, Rules},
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
    pub xwayland: XwaylandConfig,
    #[serde(default)]
    pub rules: Vec<RuleConfig>,
    /// Команды при запуске, каждая через `sh -c`.
    #[serde(default)]
    pub autostart: Vec<String>,
    #[serde(default)]
    pub ipc: IpcConfig,
    #[serde(default)]
    pub permissions: PermissionsConfig,
    #[serde(default)]
    pub workspaces: WorkspacesConfig,
    #[serde(default)]
    pub render: RenderConfig,
    #[serde(default)]
    pub config: FilesConfig,
    #[serde(default)]
    pub session: SessionConfig,
    pub binds: crate::binds::Table,
    /// Режимы клавиш: в режиме вместо `[binds]` работают его сочетания.
    #[serde(default)]
    pub modes: BTreeMap<String, crate::binds::Table>,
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

/// Как переключаются столы.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct WorkspacesConfig {
    /// `workspace N` на уже открытом столе N — на стол, открытый до него.
    pub back_and_forth: bool,
    /// `workspace next` после последнего стола — на первый, `prev` перед
    /// первым — на последний.
    pub wrap: bool,
    /// Окно, перенесённое на другой стол, уводит за собой: стол
    /// открывается, фокус — окну.
    pub follow: bool,
}

/// Таблица `[config]`: сам конфиг.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct FilesConfig {
    /// Применять изменения файлов и Соли на ходу.
    pub watch: bool,
}

impl Default for FilesConfig {
    fn default() -> Self {
        Self { watch: true }
    }
}

/// Таблица `[session]`.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct SessionConfig {
    /// Отдать дисплей systemd и поднять alchemist-session.target.
    pub systemd: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self { systemd: true }
    }
}

/// Как кадры программ попадают на монитор. Оба ключа нужны, чтобы найти
/// виновника, если картинка в игре дёргается: выключить по одному и
/// сравнить.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct RenderConfig {
    /// Явная синхронизация (linux-drm-syncobj-v1) для тех, кто её умеет:
    /// Vulkan-игр и Xwayland. Применяется после перезапуска.
    pub explicit_sync: bool,
    /// Полноэкранное окно идёт на монитор как есть, без копирования в кадр
    /// композитора. Применяется на ходу.
    pub direct_scanout: bool,
    /// Окнам, которых не видно (скрытый стол, блокировка, погашенные
    /// мониторы), — кадр раз в столько миллисекунд, пока они его ждут: иначе
    /// программа замирает и не отвечает. 0 — не слать. Применяется на ходу.
    pub hidden_frames: u64,
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            explicit_sync: true,
            direct_scanout: true,
            hidden_frames: 1000,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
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
    /// Прятать курсор, пока печатают.
    #[cfg_attr(not(feature = "cursor-hide"), allow(dead_code))]
    pub hide_cursor_typing: bool,
    /// И когда мышь стоит столько секунд; 0 — не прятать.
    #[cfg_attr(not(feature = "cursor-hide"), allow(dead_code))]
    pub hide_cursor_after: u32,
    pub mouse: PointerConfig,
    pub touchpad: PointerConfig,
}

/// Настройки libinput для мышей или тачпадов. Чего нет — как решил libinput.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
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

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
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
            hide_cursor_typing: false,
            hide_cursor_after: 0,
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
    /// Выключен — подключён, но не горит, и столов у него нет.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Режим; без него — тот, что монитор называет предпочтительным.
    pub mode: Option<ModeSpec>,
    /// Левый верхний угол в логических пикселях; без него — справа от
    /// остальных мониторов.
    pub position: Option<[i32; 2]>,
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default)]
    pub transform: Turn,
    /// Переменная частота: кадр показывают, когда он готов.
    #[serde(default)]
    pub vrr: bool,
}

/// Как повёрнута картинка, словами wl_output: против часовой стрелки.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Turn {
    #[default]
    Normal,
    #[serde(rename = "90")]
    Quarter,
    #[serde(rename = "180")]
    Half,
    #[serde(rename = "270")]
    ThreeQuarters,
    Flipped,
    #[serde(rename = "flipped-90")]
    FlippedQuarter,
    #[serde(rename = "flipped-180")]
    FlippedHalf,
    #[serde(rename = "flipped-270")]
    FlippedThreeQuarters,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: None,
            position: None,
            scale: 1.0,
            transform: Turn::Normal,
            vrr: false,
        }
    }
}

fn one() -> f64 {
    1.0
}

fn yes() -> bool {
    true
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

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Modifier {
    #[default]
    Auto,
    Super,
    Alt,
    Ctrl,
}

/// Откуда берётся конфиг: слои из описания модуля.
pub struct Source {
    /// Системные файлы, от менее важного к более важному.
    system: Vec<PathBuf>,
    user: Option<PathBuf>,
    /// `--config`: файл обязан быть.
    explicit: bool,
    sal: Option<sal::Values>,
}

impl Source {
    pub fn new(explicit: Option<&Path>) -> Self {
        let dirs = env::var("XDG_CONFIG_DIRS")
            .ok()
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| "/etc/xdg".into());
        // Первая папка в списке главнее: идём с конца.
        let system = dirs
            .split(':')
            .filter(|d| Path::new(d).is_absolute())
            .rev()
            .map(|d| Path::new(d).join("alchemist/config.toml"))
            .collect();
        let sal = sal::Values::open("alchemist")
            .inspect_err(|e| warn!("Соль: {e}"))
            .ok();
        Self {
            system,
            user: explicit.map(Path::to_path_buf).or_else(user_path),
            explicit: explicit.is_some(),
            sal,
        }
    }

    /// Слои, которые есть сейчас: для `--check`.
    pub fn layers(&self) -> Vec<PathBuf> {
        let sal = self.sal.as_ref().map(sal::Values::path);
        (self.system.iter().chain(&self.user).cloned())
            .chain(sal)
            .filter(|p| p.exists())
            .collect()
    }

    /// Конфиг из всех слоёв и таблица, из которой он разобран: по ней видно,
    /// что поменялось. Ошибка в файле — ошибка; Соль с ошибкой
    /// пропускается: её пишут программы, и запуск от неё зависеть не должен.
    pub fn load(&self) -> Result<(Config, toml::Table)> {
        let (mut config, mut table) = self.load_files()?;
        if let Some(values) = &self.sal {
            let name = values.path().display().to_string();
            match values.toml() {
                Ok(Some(over)) => {
                    let mut next = table.clone();
                    merge_keys(&mut next, over);
                    match parse(next.clone()) {
                        Ok(with) => (table, config) = (next, with),
                        Err(e) => warn!("конфиг: {name} пропущен: {e:#}"),
                    }
                }
                Ok(None) => {}
                Err(e) => warn!("конфиг: {name} пропущен: {e}"),
            }
        }
        Ok((config, table))
    }

    /// То же без Соли — то, к чему вернёт «как в конфиге».
    pub fn load_files(&self) -> Result<(Config, toml::Table)> {
        let mut table: toml::Table = DEFAULT.parse().context("встроенный конфиг")?;
        let mut config = parse(table.clone()).context("ошибка во встроенном конфиге")?;
        for path in self.system.iter().chain(&self.user) {
            let required = self.explicit && self.user.as_ref() == Some(path);
            let text = match fs::read_to_string(path) {
                Ok(text) => text,
                Err(e) if e.kind() == io::ErrorKind::NotFound && !required => continue,
                Err(e) => {
                    return Err(e).with_context(|| format!("не прочитать {}", path.display()));
                }
            };
            let error = || format!("ошибка в {}", path.display());
            let over: toml::Table = text.parse().with_context(error)?;
            for (key, value) in over {
                table.insert(key, value);
            }
            config = parse(table.clone()).with_context(error)?;
        }
        Ok((config, table))
    }

    /// За чем следить: файлы всех слоёв и, в NixOS, смена системы — после
    /// `rebuild switch` путь в /etc/xdg прежний, а за ним уже новый файл.
    pub fn watch(&self) -> Vec<sal::Watch> {
        let mut watches = Vec::new();
        let mut add = |what: &Path, watch: Result<sal::Watch>| match watch {
            Ok(watch) => watches.push(watch),
            Err(e) => debug!("конфиг: не следить за {}: {e:#}", what.display()),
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

/// Ключи `over` поверх `base`; вложенные таблицы — тоже по ключам.
fn merge_keys(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(base)), toml::Value::Table(over)) => merge_keys(base, over),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Встроенный конфиг, поверх него — таблицы `user`.
#[cfg(test)]
pub fn merge(user: Option<&str>) -> Result<Config> {
    let mut table: toml::Table = DEFAULT.parse()?;
    if let Some(text) = user {
        let user: toml::Table = text.parse()?;
        for (key, value) in user {
            table.insert(key, value);
        }
    }
    parse(table)
}

/// Конфиг из таблицы, с проверками, которые serde не делает.
fn parse(table: toml::Table) -> Result<Config> {
    let config: Config = toml::Value::Table(table).try_into()?;
    if let Err(e) = config.animations.check() {
        bail!(e);
    }
    Rules::compile(&config.rules)?;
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
    fn everything_can_be_off() {
        let built_in = merge(None).unwrap();
        assert!(built_in.config.watch && built_in.session.systemd && built_in.ipc.enabled);
        let own = "[config]\nwatch = false\n[session]\nsystemd = false\n[ipc]\nenabled = false";
        let own = merge(Some(own)).unwrap();
        assert!(!own.config.watch && !own.session.systemd && !own.ipc.enabled);
    }

    #[test]
    fn render() {
        let built_in = merge(None).unwrap().render;
        assert_eq!(built_in, RenderConfig::default());
        assert!(built_in.explicit_sync && built_in.direct_scanout);
        // Без таблицы вовсе — то же, что встроенное.
        let mut table: toml::Table = DEFAULT.parse().unwrap();
        table.remove("render");
        assert_eq!(parse(table).unwrap().render, RenderConfig::default());
        // Свой [render] заменяет встроенный целиком: чего нет — по умолчанию.
        let own = merge(Some("[render]\ndirect-scanout = false\n"))
            .unwrap()
            .render;
        assert!(own.explicit_sync && !own.direct_scanout);
        assert!(merge(Some("[render]\nvsync = false\n")).is_err());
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

    #[cfg(feature = "animations")]
    #[test]
    fn animations() {
        use crate::animation::Slide;

        let config = merge(None).unwrap();
        assert!(config.animations.motion("open", None).enabled);
        let config = merge(Some(
            "[animations]\nworkspace-slide = \"vertical\"\n[animations.default]\ncurve = [0.05, 0.9, 0.1, 1.05]\n",
        ))
        .unwrap();
        let a = &config.animations;
        assert_eq!(a.workspace_slide, Slide::Vertical);
        // Своя таблица заменила встроенную, длительности видов — свои.
        assert_eq!(a.motion("move", None).duration.as_millis(), 320);
        assert!(merge(Some("[animations.default]\ncurve = \"bounce\"\n")).is_err());
        assert!(merge(Some("[animations.default]\nslowdown = 0\n")).is_err());
        assert!(merge(Some("[animations.wobble]\nduration = 9\n")).is_err());
        // Старый плоский вид — ошибка, а не тихо пропущенная настройка.
        assert!(merge(Some("[animations]\nwindows = 250\n")).is_err());
    }

    /// Папка во временном каталоге, стирается в конце.
    #[cfg(feature = "animations")]
    struct Dir(PathBuf);

    #[cfg(feature = "animations")]
    impl Dir {
        fn new(name: &str) -> Self {
            let dir = env::temp_dir().join(format!("alchemist-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    #[cfg(feature = "animations")]
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(feature = "animations")]
    #[test]
    fn layers_go_system_user_sal() {
        let dir = Dir::new("config-layers");
        let system = dir.0.join("system.toml");
        let user = dir.0.join("user.toml");
        fs::write(
            &system,
            "[layout]\ndefault = \"tiling\"\n\n[animations.default]\nduration = 100\ncurve = \"linear\"\n",
        )
        .unwrap();
        fs::write(&user, "[animations.open]\nduration = 50\n").unwrap();
        let values = sal::Values::in_dir("alchemist", dir.0.join("sal"))
            .unwrap()
            .with_locks(dir.0.join("alchemist.locks.json"));
        values.set("animations.open.enabled", &false).unwrap();
        values.set("input.focus-follows-mouse", &false).unwrap();
        fs::write(
            dir.0.join("alchemist.locks.json"),
            r#"{"input": {"focus-follows-mouse": "configuration.nix:7"}}"#,
        )
        .unwrap();
        let source = Source {
            system: vec![system],
            user: Some(user.clone()),
            explicit: false,
            sal: Some(values),
        };
        let (config, _) = source.load().unwrap();
        assert_eq!(config.layout.default, "tiling");
        // Своя таблица [animations] заменила системную целиком.
        let open = config.animations.motion("open", None);
        assert_eq!(open.duration.as_millis(), 50);
        assert_eq!(
            open.curve,
            crate::animation::Curve::Named(crate::animation::Named::EaseOutCubic)
        );
        // Соль — по ключам, кроме закреплённого.
        assert!(!open.enabled);
        assert!(config.input.focus_follows_mouse);

        // Сломанная Соль пропускается, сломанный файл — ошибка.
        let sal = source.sal.as_ref().unwrap();
        fs::write(sal.path(), "{ animations.open.duration = \"долго\"; }\n").unwrap();
        let (config, _) = source.load().unwrap();
        assert_eq!(
            config.animations.motion("open", None).duration.as_millis(),
            50
        );
        fs::write(&user, "[animations.open]\nduratoin = 5\n").unwrap();
        let error = format!("{:#}", source.load().unwrap_err());
        assert!(error.contains("user.toml"), "{error}");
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
