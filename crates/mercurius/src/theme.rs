//! Тема: цвета, шрифт, формы и анимации. Одна на все программы, и
//! меняется на ходу: см. [`ThemeSource`].

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Deserializer};
use tracing::{debug, warn};
use transmutatio::{Motion, MotionConfig};

const DEFAULT: &str = include_str!("../theme.toml");

/// Стадия Великого делания: палитра целиком, ключ `stage` темы. Цвета
/// нигредо — в самой theme.toml, остальные — слоем поверх неё.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Stage {
    #[default]
    Nigredo,
    Albedo,
    Citrinitas,
    Rubedo,
}

impl Stage {
    pub const ALL: [Self; 4] = [Self::Nigredo, Self::Albedo, Self::Citrinitas, Self::Rubedo];

    /// Имя в конфиге, оно же латинское название.
    pub fn name(self) -> &'static str {
        match self {
            Self::Nigredo => "nigredo",
            Self::Albedo => "albedo",
            Self::Citrinitas => "citrinitas",
            Self::Rubedo => "rubedo",
        }
    }

    /// По-русски: «чёрное делание».
    pub fn title(self) -> &'static str {
        match self {
            Self::Nigredo => "чёрное делание",
            Self::Albedo => "белое делание",
            Self::Citrinitas => "жёлтое делание",
            Self::Rubedo => "красное делание",
        }
    }

    /// Палитра стадии целиком — показать её в карточке выбора, не меняя
    /// тему.
    pub fn palette(self) -> Colors {
        let table = base(self).expect("встроенная палитра разбирается всегда");
        Theme::from_table(table)
            .expect("встроенная тема разбирается всегда")
            .colors
    }

    fn colors(self) -> Option<&'static str> {
        match self {
            Self::Nigredo => None,
            Self::Albedo => Some(include_str!("../stages/albedo.toml")),
            Self::Citrinitas => Some(include_str!("../stages/citrinitas.toml")),
            Self::Rubedo => Some(include_str!("../stages/rubedo.toml")),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Theme {
    pub stage: Stage,
    pub colors: Colors,
    pub font: Font,
    pub shape: Shape,
    pub icons: IconTheme,
    pub appear: Appear,
    pub construct: Construct,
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
    /// Главное: знак, часы, выбранное.
    pub text_strong: Rgba,
    pub text_muted: Rgba,
    pub text_faint: Rgba,
    pub accent: Rgba,
    pub accent_text: Rgba,
    pub focus: Rgba,
    pub selection: Rgba,
    pub card: Rgba,
    pub separator: Rgba,
    pub line: Rgba,
    pub line_strong: Rgba,
    /// Затемнение экрана под лаунчером.
    pub scrim: Rgba,
    /// Единственный цвет монохромной темы: то, что требует внимания.
    pub signal: Rgba,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Font {
    pub family: String,
    pub size: f32,
    pub mono: String,
    pub display: String,
    pub symbols: String,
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

/// Как появляется поверхность.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Look {
    /// Проявляется со сдвигом.
    Fade,
    /// «Построением»: `crate::construct`.
    Construct,
    /// «Ртутью»: её рисует Alchemist (плагин `mercury`), а поверхность
    /// только говорит ему, где её плашки, и своей анимации не играет.
    Mercury,
}

impl Look {
    pub fn name(self) -> &'static str {
        match self {
            Self::Fade => "fade",
            Self::Construct => "construct",
            Self::Mercury => "mercury",
        }
    }
}

/// Вид появления: общий и свой у отдельных поверхностей.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Appear {
    pub style: Look,
    pub settings: Option<Look>,
    pub lock: Option<Look>,
    pub launcher: Option<Look>,
    pub menu: Option<Look>,
    pub notification: Option<Look>,
    pub center: Option<Look>,
    pub osd: Option<Look>,
    /// Сама панель: сразу или «ртутью».
    pub bar: Option<Look>,
    /// Страница внутри окна: раздел настроек сменился другим.
    pub page: Option<Look>,
    /// Выпадающий список.
    pub list: Option<Look>,
    /// Подсветка выбранного и бегунки: разделы, кнопки выбора.
    pub widgets: Option<Look>,
}

impl Appear {
    /// Поверхность `name`; незнакомая — как все.
    pub fn look(&self, name: &str) -> Look {
        self.own(name).unwrap_or(self.style)
    }

    /// Своё у поверхности `name`, если задано.
    pub fn own(&self, name: &str) -> Option<Look> {
        match name {
            "settings" => self.settings,
            "lock" => self.lock,
            "launcher" => self.launcher,
            "menu" => self.menu,
            "notification" => self.notification,
            "center" => self.center,
            "osd" => self.osd,
            "bar" => self.bar,
            "page" => self.page,
            "list" => self.list,
            "widgets" => self.widgets,
            _ => None,
        }
    }
}

/// «Построение»: знак и линии. Время шагов — в `[motion]`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Construct {
    /// На сколько градусов поворачивается знак.
    pub turn: f64,
    /// Линии идут, когда знак прошёл эту долю своего времени.
    pub lines_start: f64,
    pub width: f64,
    /// Штрих и пробел, точек; хоть один ноль — сплошная.
    pub dash: f64,
    pub gap: f64,
    pub opacity: f64,
    /// Цвет линий; не задан — цвет текста.
    pub color: Option<Rgba>,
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
        let user = user.map(toml::from_str::<toml::Table>).transpose()?;
        let mut table = base(user.as_ref().and_then(stage_of).unwrap_or_default())?;
        if let Some(user) = user {
            merge(&mut table, user);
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
        let mut motion = Motion::default().with(names.iter().filter_map(|n| self.motion.get(n)));
        // Появление и уход «ртутью» рисует композитор: своё — сразу.
        if matches!(what, "open" | "close") && self.appear.look(kind) == Look::Mercury {
            motion.enabled = false;
        }
        motion
    }
}

/// Откуда берётся тема и за чем следить, чтобы менять её на ходу. Слои,
/// каждый поверх предыдущего:
/// 1. встроенная (theme.toml в исходниках) и палитра стадии: `stage`
///    выбирает последний слой, где она есть;
/// 2. системная: `mercurius/theme.toml` в `$XDG_CONFIG_DIRS`, обычно
///    `/etc/xdg` (в NixOS её собирает `custom.mercurius.settings`);
/// 3. своя: `~/.config/mercurius/theme.toml` или `--theme ПУТЬ`;
/// 4. выбор из интерфейса — Соль (`sal/mercurius.nix`), кроме разделов
///    ролей: они — настройки панели, обоев и прочих (`config::ROLES`).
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
        let system = crate::config::system_paths("theme.toml");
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

    /// Те же слои, но без Соли: тема «как в конфиге» — с чем сравнивают выбор
    /// из интерфейса (ползунок с чёрточкой, «в конфиге 13»).
    pub fn without_sal(mut self) -> Self {
        self.sal = None;
        self
    }

    /// Тема из всех слоёв.
    pub fn load(&self) -> Result<Theme> {
        // Стадия — подложка под все слои, а выбрать её может любой из них:
        // сначала узнаём, какая вышла, потом кладём слои на её палитру.
        let theme = self.load_on(Stage::default(), Quiet(false))?;
        if theme.stage == Stage::default() {
            return Ok(theme);
        }
        self.load_on(theme.stage, Quiet(true))
    }

    /// Все слои на палитре стадии `stage`.
    fn load_on(&self, stage: Stage, quiet: Quiet) -> Result<Theme> {
        let mut table = base(stage).context("встроенная тема")?;
        for path in &self.system {
            layer_file(&mut table, path, quiet);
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
                layer_file(&mut table, path, quiet);
            }
        }
        if let Some(values) = &self.sal {
            // Закреплённое в Nix — из конфига, даже если в Соли осталось.
            let over = crate::config::theme_layer(values);
            layer(
                &mut table,
                &values.path().display().to_string(),
                over,
                quiet,
            );
        }
        Theme::from_table(table)
    }

    /// Файлы, от которых зависит тема, — чтобы следить за ними самому (в
    /// Alchemist — через `Core::watch_file`). Готовая слежка — `watch`.
    pub fn paths(&self) -> Vec<PathBuf> {
        let system = PathBuf::from("/run/current-system");
        (self.system.iter().chain(&self.user).cloned())
            .chain(system.exists().then_some(system))
            .chain(self.sal.as_ref().map(sal::Values::path))
            .collect()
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

/// Забыть выбранный в интерфейсе вид: снова тема из конфига. Разделы ролей
/// (`config::ROLES`) остаются.
pub fn forget(values: &sal::Values) -> sal::Result<()> {
    let all = values.all()?;
    let roles = crate::config::ROLES;
    let (kept, theme): (Vec<&str>, Vec<&str>) = (all.as_object().into_iter().flatten())
        .map(|(key, _)| key.as_str())
        .partition(|key| roles.contains(key));
    if kept.is_empty() {
        values.forget_all()?;
        return Ok(());
    }
    for key in theme {
        values.forget(&sal::key(&[key]))?;
    }
    Ok(())
}

fn user_theme() -> Option<PathBuf> {
    Some(crate::config::user_dir()?.join("theme.toml"))
}

use crate::config::{merge, read_toml};

/// Встроенная тема с палитрой стадии `stage`.
fn base(stage: Stage) -> Result<toml::Table> {
    let mut table: toml::Table = toml::from_str(DEFAULT)?;
    if let Some(colors) = stage.colors() {
        merge(&mut table, toml::from_str(colors)?);
    }
    Ok(table)
}

/// Стадия, если она в таблице названа (и названа верно).
fn stage_of(table: &toml::Table) -> Option<Stage> {
    table.get("stage")?.clone().try_into().ok()
}

/// Слои кладутся второй раз (на палитру другой стадии): об ошибках уже
/// сказано в первый.
#[derive(Clone, Copy)]
struct Quiet(bool);

/// Кладёт слой поверх, если с ним тема разбирается; иначе пропускает.
fn layer(
    table: &mut toml::Table,
    name: &str,
    over: Result<Option<toml::Table>>,
    Quiet(quiet): Quiet,
) {
    let skip = |e: anyhow::Error| {
        if !quiet {
            warn!("тема: {name} пропущен: {e:#}");
        }
    };
    let over = match over {
        Ok(Some(over)) => over,
        Ok(None) => return,
        Err(e) => return skip(e),
    };
    let mut next = table.clone();
    merge(&mut next, over);
    match Theme::from_table(next.clone()) {
        Ok(_) => *table = next,
        Err(e) => skip(e),
    }
}

/// Файл-слой темы: как `layer`, но ошибка идёт в `report` (журнал и
/// уведомление с файлом, строкой и подсказкой).
fn layer_file(table: &mut toml::Table, path: &Path, Quiet(quiet): Quiet) {
    use crate::config_error::Problem;

    let report = |problem: &Problem| {
        if !quiet {
            crate::config_error::report(problem);
        }
    };

    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            if !quiet {
                warn!("тема: {} пропущен: {e}", path.display());
            }
            return;
        }
    };
    let over: toml::Table = match toml::from_str(&text) {
        Ok(over) => over,
        Err(e) => {
            report(&Problem {
                path,
                text: &text,
                message: e.message(),
                span: e.span(),
                over: None,
                builtin: DEFAULT,
            });
            return;
        }
    };
    let mut next = table.clone();
    merge(&mut next, over.clone());
    match Theme::from_table(next.clone()) {
        Ok(_) => *table = next,
        Err(e) => {
            let typed = e.downcast_ref::<toml::de::Error>();
            let message = typed.map_or_else(|| format!("{e:#}"), |t| t.message().to_string());
            report(&Problem {
                path,
                text: &text,
                message: &message,
                span: typed.and_then(|t| t.span()),
                over: Some(&over),
                builtin: DEFAULT,
            });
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
        assert_eq!(theme.colors.text, Rgba::parse("#e0d0ab").unwrap());
        assert_eq!(theme.stage, Stage::Nigredo);
    }

    #[test]
    fn every_stage_is_a_whole_palette() {
        let nigredo = Theme::default().colors;
        for stage in Stage::ALL {
            let theme = Theme::parse(Some(&format!("stage = \"{}\"\n", stage.name()))).unwrap();
            assert_eq!(theme.stage, stage);
            assert_eq!(theme.colors == nigredo, stage == Stage::Nigredo);
            // Забытый в палитре ключ остался бы от нигредо.
            if let Some(colors) = stage.colors() {
                let own: toml::Table = toml::from_str(colors).unwrap();
                let all: toml::Table = toml::from_str(DEFAULT).unwrap();
                let keys = |t: &toml::Table| -> Vec<String> {
                    t["colors"].as_table().unwrap().keys().cloned().collect()
                };
                assert_eq!(keys(&own), keys(&all), "{}", stage.name());
            }
        }
        assert!(Theme::parse(Some("stage = \"nigrido\"\n")).is_err());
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
    fn stage_from_any_layer_lies_under_all_of_them() {
        let (dir, source) = source("stage");
        let red = Rgba([255, 0, 0, 255]);
        // Цвет из системного слоя — поверх стадии, выбранной слоем выше.
        std::fs::write(
            dir.join("xdg/mercurius/theme.toml"),
            "stage = \"rubedo\"\n[colors]\nsignal = \"#ff0000\"\n",
        )
        .unwrap();
        let values = source.sal.as_ref().unwrap();
        values.set("stage", "albedo").unwrap();
        let theme = source.load().unwrap();
        let albedo = Theme::parse(Some("stage = \"albedo\"\n")).unwrap();
        assert_eq!(theme.stage, Stage::Albedo);
        assert_eq!(theme.colors.background, albedo.colors.background);
        assert_eq!(theme.colors.signal, red);

        // Неизвестная стадия: слой пропущен, действует та, что под ним.
        values.set("stage", "nigrido").unwrap();
        assert_eq!(source.load().unwrap().stage, Stage::Rubedo);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Разделы ролей в том же файле Соли теме не мешают, даже сломанные.
    #[test]
    fn role_sections_in_sal_are_not_theme() {
        let (dir, source) = source("roles");
        let values = source.sal.as_ref().unwrap();
        values.set("stage", "albedo").unwrap();
        values.set("wallpaper.art.style", "orrery").unwrap();
        values.set("bar", "не раздел").unwrap();
        assert_eq!(source.load().unwrap().stage, Stage::Albedo);

        // «Как в конфиге» забывает вид, а не роли.
        forget(values).unwrap();
        assert_eq!(source.load().unwrap().stage, Stage::default());
        assert_eq!(
            values
                .get::<String>("wallpaper.art.style")
                .unwrap()
                .as_deref(),
            Some("orrery")
        );
        values.forget("wallpaper").unwrap();
        values.forget("bar").unwrap();
        values.set("font.size", &17).unwrap();
        forget(values).unwrap();
        assert!(!values.path().exists(), "ролей нет — файл не нужен");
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
            Duration::from_millis(210)
        );
    }
}
