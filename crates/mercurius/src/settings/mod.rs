//! `mercurius settings` — приложение настроек: окно, где выбор пишется в
//! Соль (`sal/mercurius.nix`), а в рукописный конфиг — никогда. Слева
//! разделы и поиск, справа — строки раздела. Кнопки «Сохранить» нет: выбор
//! применяется сразу, тема меняется на ходу у всех программ.
//!
//! Раздел — список описаний строк ([`rows`]); чистая логика (что лежит в
//! Соли, закреплено ли в Nix, поиск) — в [`model`].

mod animations;
mod knobs;
mod lists;
mod looks;
mod model;
mod monitors;
mod motion;
mod motion_view;
mod power;
#[cfg(feature = "settings-rebuild")]
mod rebuild;
mod rows;
#[cfg(feature = "settings-sound")]
mod sound;
mod widgets;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};

use anyhow::{Result, bail};
use mercurius::{
    layout::{Align, Group},
    shell::{Program, Shell, Spec, SurfaceId, WindowSpec, run},
    text::{Fonts, TextStyle},
    theme::{Stage, Theme, ThemeSource},
    ui::Ui,
    widget::{Key, KeyName, Response},
    widgets::{Button, Choice, Label, Select, SelectOption, Slider, TextInput, Toggle},
};
use serde_json::json;

use lists::{Edit, Layout, PluginInfo, RULE, Side};
use model::{Salt, Section, choices, family_value, filter, first_family, number, pinned};
use motion::Owner;
use rows::{
    BUILTIN, Control, FontKind, Reader, Roles, Row, config_note, decimal, find, option_of, snap,
    theme_family, theme_number,
};
use widgets::{CONTROL_W, GlyphButton, Locked, NavItem, StageCard};

/// Размеры крупных надписей — во сколько раз больше текста темы (на макете
/// при тексте 14: заголовок раздела около 72, «Настройки» около 40).
const SECTION_TITLE: f32 = 5.0;
const APP_TITLE: f32 = 2.9;

/// Правая часть окна — прокручиваемая группа с этим именем.
const CONTENT: &str = "content";
/// Левая колонка — тоже, со своей прокруткой.
const SIDEBAR: &str = "sidebar";

/// Уже этого (при тексте 13; крупнее текст — больше) окно — узкое: половина
/// экрана. Колонка слева и поля меньше, пояснения — во всю строку под
/// выбором, слой анимации раскрывается под своей строкой.
const NARROW: f64 = 1240.0;
/// Ширина окна, пока композитор не сказал свою.
const WIDTH: u32 = 1600;

/// Через сколько перечитать плагины после щелчка: Alchemist успеет применить.
const RECHECK: Duration = Duration::from_millis(500);

/// Начало имени текстового поля строки: `text:ключ=значение`.
const TEXT: &str = "text:";

/// Отступ в «Закрепить в Nix»: ключ в памяти программы, шаг и предел.
const INDENT: &str = "settings.freeze-indent";
const INDENT_STEP: usize = 2;
const INDENT_MAX: usize = 40;

/// Таймер: Соль поменялась, пора перестроить окно.
const SYNC: u64 = 1;
/// Таймер: прошла секунда пробы режима монитора.
const TICK: u64 = 2;
/// Таймер: пришли новости о звуке.
#[cfg(feature = "settings-sound")]
const SOUND: u64 = 3;
/// Подождать, пока тема подхватит новый файл Соли: иначе окно на миг
/// покажет старые значения.
const SYNC_DELAY: Duration = Duration::from_millis(60);

const TEXT_FONTS: [&str; 8] = [
    "Geist",
    "Inter",
    "IBM Plex Sans",
    "Noto Sans",
    "Cantarell",
    "Roboto",
    "Source Sans 3",
    "DejaVu Sans",
];
const MONO_FONTS: [&str; 8] = [
    "Martian Mono",
    "JetBrains Mono",
    "JuliaMono",
    "Fira Code",
    "IBM Plex Mono",
    "Iosevka",
    "DejaVu Sans Mono",
    "Noto Sans Mono",
];
const DISPLAY_FONTS: [&str; 6] = [
    "Cormorant",
    "EB Garamond",
    "Playfair Display",
    "Noto Serif",
    "Source Serif 4",
    "DejaVu Serif",
];

fn candidates(kind: FontKind) -> &'static [&'static str] {
    match kind {
        FontKind::Text => &TEXT_FONTS,
        FontKind::Mono => &MONO_FONTS,
        FontKind::Display => &DISPLAY_FONTS,
    }
}

/// `mercurius settings`.
pub fn main(args: &[String], theme_path: Option<PathBuf>) -> Result<()> {
    if let Some(other) = args.first() {
        bail!("настройки: непонятный аргумент «{other}»; см. mercurius --help");
    }
    let source = ThemeSource::new(theme_path.clone());
    let theme = source.load()?;
    run(Settings::new(theme_path), theme, Some(source))
}

struct Settings {
    values: Option<sal::Values>,
    /// Соль Alchemist: туда пишется `plugins`.
    alchemist: Option<sal::Values>,
    /// Соль опций NixOS и какие из них можно менять.
    system: Option<sal::Values>,
    system_knobs: Option<Vec<knobs::KnobInfo>>,
    #[cfg(feature = "settings-rebuild")]
    rebuild: rebuild::State,
    plugins: Plugins,
    /// Ручки `[input]`; приходят вместе с плагинами.
    input_knobs: Result<Vec<knobs::KnobInfo>, String>,
    animations: animations::State,
    monitors: monitors::State,
    /// Таймер пробы режима уже идёт.
    monitors_ticking: bool,
    #[cfg(feature = "settings-sound")]
    sound: sound::State,
    #[cfg(feature = "settings-power")]
    power: power::State,
    /// Что ползунок записал последним: чтобы не писать одно и то же.
    slid: HashMap<&'static str, f64>,
    /// То же у ручек плагинов: ключ и записанное.
    knob_last: Option<(String, Option<sal::Value>)>,
    /// Ручка, чьё поле не принято, и почему: видно в её строке.
    knob_error: Option<(String, String)>,
    /// Развёрнутые длинные группы ручек.
    unfolded: HashSet<String>,
    /// Плагин, чьи ручки раскрыты.
    open_plugin: Option<String>,
    theme_path: Option<PathBuf>,
    section: Section,
    query: String,
    /// Окно «Закрепить в Nix»: вывод `freeze` или причина, почему его нет.
    freeze: Option<Result<String, String>>,
    /// Память программы: отступ — привычка, а не настройка вида.
    memory: Option<sal::State>,
    /// Сколько пробелов ставить перед строками «Закрепить в Nix».
    indent: usize,
    /// Какие из шрифтов-кандидатов есть в системе.
    installed: Option<Vec<&'static str>>,
    status: String,
    sync_pending: bool,
    window: Option<SurfaceId>,
    /// Окно узкое: см. [`NARROW`].
    narrow: bool,
}

/// Что окно знает на момент сборки.
struct Snapshot {
    salt: Salt,
    /// Тема без Соли: «как в конфиге».
    config: Theme,
    /// Разделы ролей со всеми слоями и без Соли.
    roles: Roles,
    config_roles: Roles,
    /// `plugins` из Соли Alchemist и где он закреплён в Nix.
    wish: Option<Vec<String>>,
    /// Вся Соль Alchemist, кроме закреплённого в Nix.
    windows: Option<sal::Value>,
    /// Сколько анимаций выбрано в Соли Alchemist.
    window_motions: usize,
    /// Сколько ручек плагинов.
    knobs: usize,
    plugins_lock: Option<String>,
    /// Соль опций NixOS.
    system: Option<sal::Value>,
}

impl Snapshot {
    /// Сколько выбрано в «Клавишах и мыши».
    fn input_count(&self) -> usize {
        animations::count(self.windows.as_ref().and_then(|w| w.get("input")))
    }

    fn monitors_count(&self) -> usize {
        animations::count(self.windows.as_ref().and_then(|w| w.get("outputs")))
    }
}

/// Что известно о плагинах Alchemist.
enum Plugins {
    /// Раздел ещё не открывали.
    Idle,
    Loading,
    Ready(Vec<PluginInfo>),
    /// Alchemist не ответил: причина.
    Down(String),
}

/// Ответ потока, который спрашивал Alchemist.
struct PluginsReply(
    Result<Vec<PluginInfo>, String>,
    Result<Vec<knobs::KnobInfo>, String>,
);

/// Спросить плагины у Alchemist. Всё, что говорит с сокетом, — здесь, в
/// своём потоке.
fn ask_plugins() -> Result<Vec<PluginInfo>, String> {
    if crate::alchemist::socket().is_none() {
        return Err("нет сокета".into());
    }
    let reply = crate::alchemist::request(&json!("plugins")).map_err(|e| format!("{e:#}"))?;
    lists::parse_plugins(&reply)
}

/// Ручки `[input]`; Alchemist старее настроек ответит ошибкой.
fn ask_input() -> Result<Vec<knobs::KnobInfo>, String> {
    let reply = crate::alchemist::request(&json!("input")).map_err(|e| format!("{e:#}"))?;
    let list = serde_json::from_value(reply).map_err(|e| format!("ответ не разобрать: {e}"))?;
    Ok(knobs::parse(list))
}

/// Разделы ролей из слоёв. Не прочиталось — раздел пустой, а строки
/// покажут значения темы или ничего.
fn load_roles(with_sal: bool) -> Roles {
    Roles::new(BUILTIN.into_iter().filter_map(|(role, builtin)| {
        let mut layers = mercurius::config::Layers::new(&format!("{role}.toml"), builtin);
        if !with_sal {
            layers = layers.without_sal();
        }
        match layers.load::<toml::Table>() {
            Ok(table) => Some((role.to_owned(), table)),
            Err(e) => {
                tracing::warn!("{role}.toml: {e:#}");
                None
            }
        }
    }))
}

impl Settings {
    fn new(theme_path: Option<PathBuf>) -> Self {
        let memory = sal::State::open("mercurius")
            .inspect_err(|e| tracing::warn!("память: {e}"))
            .ok();
        let indent = (memory.as_ref())
            .and_then(|memory| memory.get::<usize>(INDENT).ok().flatten())
            .map_or(0, |n| n.min(INDENT_MAX));
        Self {
            memory,
            indent,
            values: sal::Values::open("mercurius")
                .inspect_err(|e| tracing::warn!("Соль: {e}"))
                .ok(),
            alchemist: sal::Values::open("alchemist")
                .inspect_err(|e| tracing::warn!("Соль Alchemist: {e}"))
                .ok(),
            system: sal::Values::open(sal::SYSTEM)
                .inspect_err(|e| tracing::warn!("Соль системы: {e}"))
                .ok(),
            system_knobs: knobs::system(),
            #[cfg(feature = "settings-rebuild")]
            rebuild: rebuild::State::new(),
            plugins: Plugins::Idle,
            input_knobs: Ok(Vec::new()),
            animations: animations::State::default(),
            monitors: monitors::State::default(),
            monitors_ticking: false,
            #[cfg(feature = "settings-sound")]
            sound: sound::State::default(),
            #[cfg(feature = "settings-power")]
            power: power::State::default(),
            slid: HashMap::new(),
            knob_last: None,
            knob_error: None,
            unfolded: HashSet::new(),
            open_plugin: None,
            theme_path,
            section: Section::Look,
            query: String::new(),
            freeze: None,
            installed: None,
            status: String::new(),
            sync_pending: false,
            window: None,
            narrow: false,
        }
    }

    fn config_theme(&self) -> Theme {
        ThemeSource::new(self.theme_path.clone())
            .without_sal()
            .load()
            .unwrap_or_default()
    }

    fn snapshot(&self) -> Snapshot {
        let salt = (self.values.as_ref())
            .and_then(|values| values.unlocked().ok())
            .map(|all| Salt::new(&all))
            .unwrap_or_default();
        let alchemist = self.alchemist.as_ref();
        let windows = alchemist.and_then(|v| v.unlocked().ok());
        Snapshot {
            salt,
            config: self.config_theme(),
            roles: load_roles(true),
            config_roles: load_roles(false),
            window_motions: animations::count(animations::salt_of(alchemist).as_ref()),
            knobs: self.knob_count(windows.as_ref()),
            windows,
            wish: alchemist.and_then(|v| v.get::<Vec<String>>("plugins").ok().flatten()),
            plugins_lock: alchemist.and_then(|v| v.locked("plugins").ok().flatten()),
            system: self.system.as_ref().and_then(|v| v.unlocked().ok()),
        }
    }

    /// Сколько ручек выбрано: таблицы плагинов в Соли. Чьи они, известно,
    /// когда Alchemist ответил.
    fn knob_count(&self, windows: Option<&sal::Value>) -> usize {
        let Plugins::Ready(list) = &self.plugins else {
            return 0;
        };
        list.iter()
            .map(|p| animations::count(windows.and_then(|w| w.get(&p.name))))
            .sum()
    }

    fn locked(&self, row: &Row) -> Option<String> {
        let values = self.values.as_ref()?;
        pinned(row, |key| values.locked(key).ok().flatten())
    }

    /// Шрифты, что можно выбрать: тот, что в конфиге, и кандидаты,
    /// установленные в системе.
    fn font_options(&mut self, kind: FontKind) -> Vec<String> {
        let config = self.config_theme();
        let installed = self.installed.get_or_insert_with(|| {
            let mut fonts = Fonts::new();
            [&TEXT_FONTS[..], &MONO_FONTS[..], &DISPLAY_FONTS[..]]
                .concat()
                .into_iter()
                .filter(|name| fonts.has_family(name))
                .collect()
        });
        let mut out = vec![first_family(theme_family(&config, kind)).to_owned()];
        for name in candidates(kind) {
            if installed.contains(name) && !out.iter().any(|o| o == name) {
                out.push((*name).to_owned());
            }
        }
        out
    }

    /// Имена виджетов, которые переживают пересборку: поле поиска (текст и
    /// фокус), ползунки и выборы (захват мыши, движение подсветки).
    fn kept_ids<'a>() -> Vec<&'a str> {
        let mut ids = vec!["search"];
        for row in rows::all_rows() {
            if !matches!(row.control, Control::Stage) {
                ids.push(row.id);
            }
        }
        ids.extend(animations::KEPT);
        ids
    }

    // Сборка окна

    fn populate(&mut self, ui: &mut Ui) {
        self.narrow = is_narrow(ui);
        let snap = self.snapshot();
        let theme = ui.theme.clone();
        // Списки шрифтов считаются до сборки: они меняют кэш. Не видно их —
        // и системные шрифты перебирать незачем.
        let fonts = if self.section == Section::Look || !self.query.trim().is_empty() {
            [FontKind::Text, FontKind::Mono, FontKind::Display]
                .map(|kind| (kind, self.font_options(kind)))
                .to_vec()
        } else {
            Vec::new()
        };
        let this = &*self;
        // Всё окно — лист цвета `card` (Ui::sheet), колонку от разделов
        // отделяет черта, как в макете.
        let side = Group::column()
            .width(if this.narrow {
                250.0 * f64::from(theme.font.size) / 13.0
            } else {
                340.0
            })
            .padding(if this.narrow { 20.0 } else { 24.0 })
            .gap(10.0)
            .scroll(SIDEBAR);
        ui.group(side, |ui| this.sidebar(ui, &snap));
        ui.separator();
        // И разделы, и список слева бывают выше окна: крутятся порознь.
        ui.group(
            Group::column()
                .grow()
                .shrinkable()
                .padding(if this.narrow { 28.0 } else { 40.0 })
                .gap(28.0)
                .scroll(CONTENT),
            |ui| {
                this.content(ui, &snap, &theme, &fonts);
            },
        );
    }

    fn sidebar(&self, ui: &mut Ui, snap: &Snapshot) {
        ui.row(|ui| {
            ui.push(
                Label::new("sign", "⊖")
                    .style(TextStyle::SYMBOL.scale(APP_TITLE))
                    .strong(),
            )
            .push(
                Label::new("app-title", "Настройки")
                    .style(TextStyle::DISPLAY.scale(APP_TITLE))
                    .strong(),
            );
        });
        ui.push(
            Label::new("app-sub", "соль · выбор из интерфейса")
                .style(TextStyle::LABEL)
                .faint(),
        );
        // Поиск без рамки: одна черта снизу и «/» справа.
        ui.group(Group::column().gap(4.0), |ui| {
            ui.row(|ui| {
                ui.push_kept(TextInput::new("search", "Найти настройку").plain().grow());
                ui.push(Label::new("search-key", "/").style(TextStyle::MONO).faint());
            });
            ui.separator();
        });
        ui.push(
            Label::new("nav-shell", "оболочка")
                .style(TextStyle::LABEL)
                .faint(),
        );
        ui.group(Group::column().gap(2.0), |ui| {
            for section in Section::ALL {
                let selected = self.query.trim().is_empty() && section == self.section;
                let mut count = snap.salt.count(section);
                if section == Section::Animations {
                    count += snap.window_motions;
                }
                if section == Section::Plugins {
                    count += snap.knobs;
                }
                if section == Section::Input {
                    count += snap.input_count();
                }
                if section == Section::Monitors {
                    count += snap.monitors_count();
                }
                if section == Section::Power {
                    let idle = snap.windows.as_ref().and_then(|w| w.get(power::PLUGIN));
                    count += animations::count(idle);
                }
                if section == Section::System {
                    count += animations::count(snap.system.as_ref());
                }
                ui.push(NavItem::new(
                    &nav_id(section),
                    section.glyph(),
                    section.title(),
                    count,
                    selected,
                    true,
                ));
            }
        });
        let current = (self.query.trim().is_empty()).then(|| nav_id(self.section));
        ui.mark("nav", current.as_deref());
        ui.spacer();
        ui.push(
            Label::new(
                "salt-count",
                &format!(
                    "◆ {} в Соли",
                    choices(
                        snap.salt.total()
                            + snap.window_motions
                            + snap.knobs
                            + snap.input_count()
                            + animations::count(snap.system.as_ref())
                    )
                ),
            )
            .style(TextStyle::LABEL),
        );
        ui.group(Group::column().gap(2.0), |ui| {
            let lines = [
                "Выбор лежит в Соли, папка sal.",
                "Чтобы он стал частью системы,",
                "закрепите его в configuration.nix.",
            ];
            for (i, line) in lines.into_iter().enumerate() {
                ui.push(Label::new(&format!("salt-help:{i}"), line).muted());
            }
        });
        ui.row(|ui| {
            ui.push(Button::new("freeze", "Закрепить в Nix")).spacer();
        });
    }

    fn content(
        &self,
        ui: &mut Ui,
        snap: &Snapshot,
        theme: &Theme,
        fonts: &[(FontKind, Vec<String>)],
    ) {
        let searching = !self.query.trim().is_empty();
        let found = filter(&self.query);
        let knobs = if searching {
            self.found_knobs()
        } else {
            Vec::new()
        };
        #[cfg(feature = "settings-sound")]
        let sound = searching && self.sound_found();
        #[cfg(not(feature = "settings-sound"))]
        let sound = false;
        // «Мониторы» и «Звук» находятся целиком, каждый — за одно.
        let count = found.len()
            + knobs.iter().map(|(.., k)| k.len()).sum::<usize>()
            + usize::from(self.monitors_found())
            + usize::from(sound);
        let (title, subtitle, reset) = if self.freeze.is_some() {
            (
                "Закрепить в Nix",
                "что перенести в configuration.nix".to_owned(),
                false,
            )
        } else if searching {
            ("Поиск", format!("найдено: {count}"), false)
        } else {
            let section = self.section;
            let reset = !section.roots().is_empty()
                || matches!(
                    section,
                    Section::Plugins
                        | Section::Input
                        | Section::Monitors
                        | Section::Power
                        | Section::System
                );
            (section.title(), section.subtitle().to_owned(), reset)
        };
        // Рядом с кнопкой такой заголовок в узком окне обрезался бы.
        let long = title.chars().count() > 12;
        let title = Label::new("title", title)
            .style(TextStyle::DISPLAY.scale(SECTION_TITLE))
            .strong()
            .shrink();
        let subtitle = Label::new("subtitle", &subtitle)
            .style(TextStyle::LABEL)
            .faint()
            .shrink();
        let reset = |ui: &mut Ui| {
            if reset {
                ui.push(Button::new("reset", "↺ Всё как в конфиге").label_style());
            }
        };
        if self.narrow {
            // Подзаголовок — во всю ширину, а не до кнопки.
            ui.group(Group::column().shrinkable(), |ui| {
                ui.group(Group::row().shrinkable(), |ui| {
                    ui.push(title).spacer();
                    if !long {
                        reset(ui);
                    }
                });
                if long {
                    ui.group(Group::row().shrinkable(), |ui| {
                        ui.push(subtitle).spacer();
                        reset(ui);
                    });
                } else {
                    ui.push(subtitle);
                }
            });
        } else {
            ui.group(Group::row().shrinkable(), |ui| {
                ui.group(Group::column().shrinkable(), |ui| {
                    ui.push(title).push(subtitle);
                });
                ui.spacer();
                reset(ui);
            });
        }
        if let Some(freeze) = &self.freeze {
            self.freeze_view(ui, freeze);
        } else if searching {
            let waiting = matches!(self.plugins, Plugins::Loading);
            if count == 0 && !waiting {
                ui.push(Label::new("none", "Ничего не найдено").faint());
            }
            self.rows_view(ui, &found, snap, theme, fonts);
            for (title, owner, knobs) in &knobs {
                let inside = Group::column().shrinkable().gap(0.0);
                ui.group(inside, |ui| {
                    ui.push(
                        Label::new(&format!("found:{owner}"), title)
                            .style(TextStyle::LABEL)
                            .muted(),
                    );
                    self.knobs_view(ui, snap, owner, knobs);
                });
            }
            if self.monitors_found() {
                self.monitors_view(ui, snap);
            }
            #[cfg(feature = "settings-sound")]
            if sound {
                self.sound_view(ui, snap);
            }
            if waiting {
                ui.push(Label::new("plugins:wait", "Спрашиваю Alchemist…").faint());
            }
        } else {
            let rows = rows::rows(self.section);
            let rows: Vec<&Row> = rows.iter().collect();
            // Громкость — первой, указатель под ней.
            #[cfg(feature = "settings-sound")]
            if self.section == Section::Sound {
                self.sound_view(ui, snap);
            }
            self.rows_view(ui, &rows, snap, theme, fonts);
            match self.section {
                Section::Bar => self.modules_view(ui, snap),
                Section::Animations => self.animations_view(ui, snap),
                Section::Plugins => self.plugins_view(ui, snap),
                Section::Input => self.input_view(ui, snap),
                Section::Monitors => self.monitors_view(ui, snap),
                Section::Power => self.power_view(ui, snap),
                Section::System => self.system_view(ui, snap),
                _ => {}
            }
        }
        ui.spacer();
        if !self.status.is_empty() {
            ui.push(Label::new("status", &self.status).muted().shrink());
        }
        // Легенда: сжимается и обрезается, а не вылезает за окно.
        let tag = |id: &str, text: &str| {
            Label::new(id, text)
                .style(TextStyle::LABEL)
                .faint()
                .shrink()
        };
        // В узком окне — столбиком.
        let legend = if self.narrow {
            Group::column()
        } else {
            Group::row()
        };
        ui.group(legend.shrinkable(), |ui| {
            ui.push(tag("legend-salt", "◆ выбрано здесь, лежит в Соли"))
                .push(tag("legend-pin", "⊣ закреплено в Nix, здесь только видно"))
                .push(tag("legend-config", "↺ как в конфиге"));
        });
        ui.push(tag(
            "legend-save",
            match self.section {
                Section::System => "«ждёт rebuild» — попадёт в систему со сборкой",
                Section::Sound => "громкость и выбор устройств помнит PipeWire, не Соль",
                _ => "кнопки «Сохранить» нет · всё применяется сразу",
            },
        ));
    }

    fn rows_view(
        &self,
        ui: &mut Ui,
        rows: &[&Row],
        snap: &Snapshot,
        theme: &Theme,
        fonts: &[(FontKind, Vec<String>)],
    ) {
        let mut at = 0;
        while at < rows.len() {
            let group = rows[at].group;
            let end = rows[at..]
                .iter()
                .position(|row| row.group != group)
                .map_or(rows.len(), |n| at + n);
            let chunk = &rows[at..end];
            ui.group(Group::column().gap(4.0), |ui| {
                ui.push(
                    Label::new(&format!("group:{group}"), group)
                        .style(TextStyle::LABEL)
                        .muted(),
                );
                for row in chunk {
                    self.row_view(ui, row, snap, theme, fonts);
                }
            });
            at = end;
        }
    }

    fn row_view(
        &self,
        ui: &mut Ui,
        row: &Row,
        snap: &Snapshot,
        theme: &Theme,
        fonts: &[(FontKind, Vec<String>)],
    ) {
        let salted = snap.salt.has_any(row.keys);
        let lock = self.locked(row);
        let id = row.id;
        if let Control::Stage = row.control {
            return self.stage_view(ui, row, theme, lock.as_deref());
        }
        let now = Reader {
            theme,
            roles: &snap.roles,
        };
        let conf = Reader {
            theme: &snap.config,
            roles: &snap.config_roles,
        };
        let mut help = row.help.to_owned();
        if salted && let Some(note) = config_note(row, &conf) {
            help = format!("{help} · в конфиге {note}");
        }
        ui.group(Group::row().shrinkable().inset(0.0, 12.0).gap(16.0), |ui| {
            ui.push(
                Label::new(&format!("{id}:mark"), if salted { "◆" } else { "" })
                    .style(TextStyle::SYMBOL.scale(0.6))
                    .reserve("◆"),
            );
            let mut name = Label::new(&format!("{id}:name"), row.name).shrink();
            name.set_strong(salted);
            let help = Label::new(&format!("{id}:help"), &help).muted().shrink();
            named(ui, self.narrow, (name, help), |ui| {
                ui.group(Group::column().gap(4.0).align(Align::End), |ui| {
                    self.control_view(ui, row, (&now, &conf), salted, lock.as_deref(), fonts);
                });
            });
            ui.push(GlyphButton::new(
                &format!("{id}:forget"),
                "↺",
                "Вернуть как в конфиге",
                salted && lock.is_none(),
            ));
        });
        ui.separator();
    }

    /// Правая часть строки: сам выбор или, если закреплено, его значение
    /// пунктиром и «закреплено в …».
    fn control_view(
        &self,
        ui: &mut Ui,
        row: &Row,
        (now, conf): (&Reader, &Reader),
        salted: bool,
        lock: Option<&str>,
        fonts: &[(FontKind, Vec<String>)],
    ) {
        let id = row.id;
        match &row.control {
            Control::Stage => {}
            Control::Font(kind) => {
                let family = theme_family(now.theme, *kind);
                let name = first_family(family);
                if lock.is_some() {
                    ui.push(Locked::new(&format!("{id}:locked"), name, Some(family)));
                } else {
                    let list = fonts.iter().find(|(k, _)| k == kind);
                    let list = list.map_or(&[][..], |(_, list)| list);
                    // Каждое имя — своим шрифтом.
                    let options = list.iter().map(|f| SelectOption::new(f).family(f));
                    let at = list.iter().position(|f| f == name);
                    push_select(ui, id, row.name, options.collect(), at);
                }
            }
            Control::Slider { min, max } => {
                let value = now.number(row.keys[0]).unwrap_or(*min as f64);
                if lock.is_some() {
                    ui.push(Locked::new(&format!("{id}:locked"), &number(value), None));
                } else {
                    let unit = |v: f64| (v - *min as f64) / (*max - *min) as f64;
                    let config = conf.number(row.keys[0]);
                    ui.row(|ui| {
                        ui.push_kept(
                            Slider::new(id, row.name, unit(value)).width(CONTROL_W - 70.0),
                        );
                        if let Some(slider) = ui.get_mut::<Slider>(id) {
                            slider.set_value(unit(value));
                            slider.set_mark((salted).then_some(config).flatten().map(unit));
                        }
                        ui.push(
                            Label::new(&format!("{id}:value"), &number(value))
                                .style(TextStyle::MONO)
                                .strong()
                                .reserve("00"),
                        );
                    });
                }
            }
            Control::Segments(segments) => {
                let selected = model::segment_of(&row.control, |key| now.number(key));
                if lock.is_some() {
                    let text = selected.map_or("—", |i| segments[i].label);
                    ui.push(Locked::new(&format!("{id}:locked"), text, None));
                } else {
                    let labels: Vec<&str> = segments.iter().map(|s| s.label).collect();
                    let at = selected.unwrap_or(0);
                    ui.push_kept(Choice::new(id, row.name, &labels, at).quiet());
                    if let Some(choice) = ui.get_mut::<Choice>(id)
                        && choice.selected() != at
                    {
                        choice.set_selected(at);
                    }
                }
            }
            Control::Range { min, max, .. } => {
                let value = now.number(row.keys[0]).unwrap_or(*min);
                if lock.is_some() {
                    ui.push(Locked::new(&format!("{id}:locked"), &decimal(value), None));
                } else {
                    let unit = |v: f64| (v - min) / (max - min);
                    let config = conf.number(row.keys[0]);
                    ui.row(|ui| {
                        ui.push_kept(
                            Slider::new(id, row.name, unit(value)).width(CONTROL_W - 70.0),
                        );
                        if let Some(slider) = ui.get_mut::<Slider>(id) {
                            slider.set_value(unit(value));
                            slider.set_mark((salted).then_some(config).flatten().map(unit));
                        }
                        ui.push(
                            Label::new(&format!("{id}:value"), &decimal(value))
                                .style(TextStyle::MONO)
                                .strong()
                                .reserve("0.00"),
                        );
                    });
                }
            }
            Control::Options(options) => {
                let selected = now.text(row.keys[0]).and_then(|v| option_of(options, v));
                if lock.is_some() {
                    let text = selected.map_or("—", |i| options[i].label);
                    ui.push(Locked::new(&format!("{id}:locked"), text, None));
                } else {
                    let labels: Vec<&str> = options.iter().map(|o| o.label).collect();
                    push_options(ui, id, row.name, &labels, selected.unwrap_or(0));
                }
            }
            Control::Text => {
                let text = now.text(row.keys[0]).unwrap_or("");
                if lock.is_some() {
                    let text = if text.is_empty() {
                        "как задумано"
                    } else {
                        text
                    };
                    ui.push(Locked::new(&format!("{id}:locked"), text, None));
                } else {
                    // Значение — в имени, как у ручек плагинов: сменилось —
                    // поле новое, нет — остаётся с тем, что успели набрать.
                    let field = format!("{TEXT}{id}={text}");
                    ui.push_kept(TextInput::new(&field, "как задумано"));
                    if let Some(input) = ui.get_mut::<TextInput>(&field)
                        && input.text().is_empty()
                    {
                        input.set_text(text);
                    }
                }
            }
            Control::Toggle => {
                let on = now.flag(row.keys[0]).unwrap_or(false);
                if lock.is_some() {
                    let text = if on {
                        "включено"
                    } else {
                        "выключено"
                    };
                    ui.push(Locked::new(&format!("{id}:locked"), text, None));
                } else {
                    ui.push_kept(Toggle::new(id, row.name, on));
                    if let Some(toggle) = ui.get_mut::<Toggle>(id)
                        && toggle.is_on() != on
                    {
                        toggle.set(on);
                    }
                }
            }
        }
        if let Some(at) = lock {
            ui.push(
                Label::new(&format!("{id}:lock"), &format!("закреплено в {at}"))
                    .style(TextStyle::LABEL)
                    .faint(),
            );
        }
    }

    /// Стадия: заголовок со строкой пояснения и четыре карточки.
    fn stage_view(&self, ui: &mut Ui, row: &Row, theme: &Theme, lock: Option<&str>) {
        ui.push(Label::new("stage:help", row.help).muted().shrink());
        if let Some(at) = lock {
            ui.push(
                Label::new("stage:lock", &format!("⊣ закреплено в {at}"))
                    .style(TextStyle::LABEL)
                    .faint(),
            );
        }
        // В узком окне — два ряда по две: иначе подписи не влезают.
        let in_row = if self.narrow { 2 } else { Stage::ALL.len() };
        ui.group(Group::column().shrinkable().gap(12.0), |ui| {
            for stages in Stage::ALL.chunks(in_row) {
                ui.group(Group::row().shrinkable().gap(12.0), |ui| {
                    for &stage in stages {
                        ui.push(StageCard::new(
                            &format!("stage:{}", stage.name()),
                            stage,
                            stage == theme.stage,
                            lock.is_some(),
                        ));
                    }
                });
            }
        });
    }

    /// Порядок модулей панели: список на каждой плашке и то, чего на
    /// панели нет. Кнопки ↑ ↓ — вместо перетаскивания (см. отчёт).
    fn modules_view(&self, ui: &mut Ui, snap: &Snapshot) {
        let layout = Layout::from_roles(&snap.roles);
        ui.group(Group::column().gap(4.0), |ui| {
            ui.push(
                Label::new("group:modules", "порядок модулей")
                    .style(TextStyle::LABEL)
                    .muted(),
            );
            for side in Side::ALL {
                let salted = snap.salt.has(side.key());
                let lock = self
                    .values
                    .as_ref()
                    .and_then(|v| v.locked(side.key()).ok().flatten());
                let sid = side.id();
                ui.group(Group::row().shrinkable().inset(0.0, 12.0).gap(16.0), |ui| {
                    ui.push(
                        Label::new(&format!("mod:{sid}:mark"), if salted { "◆" } else { "" })
                            .style(TextStyle::SYMBOL.scale(0.6))
                            .reserve("◆"),
                    );
                    let mut name = Label::new(&format!("mod:{sid}:title"), side.title());
                    name.set_strong(salted);
                    ui.push(name).spacer();
                    if let Some(at) = &lock {
                        ui.push(
                            Label::new(&format!("mod:{sid}:lock"), &format!("закреплено в {at}"))
                                .style(TextStyle::LABEL)
                                .faint(),
                        );
                    }
                    ui.push(GlyphButton::new(
                        &format!("mod:{sid}:forget"),
                        "↺",
                        "Вернуть как в конфиге",
                        salted && lock.is_none(),
                    ));
                });
                let list = layout.side(side);
                for (i, name) in list.iter().enumerate() {
                    let free = lock.is_none();
                    ui.group(Group::row().shrinkable().inset(0.0, 4.0).gap(12.0), |ui| {
                        let text = if name == RULE { "|  черта" } else { name };
                        ui.push(Label::new(&format!("mod:{sid}:{i}:name"), text))
                            .spacer();
                        ui.push(GlyphButton::new(
                            &format!("mod:{sid}:{i}:up"),
                            "↑",
                            "Выше",
                            free && i > 0,
                        ));
                        ui.push(GlyphButton::new(
                            &format!("mod:{sid}:{i}:down"),
                            "↓",
                            "Ниже",
                            free && i + 1 < list.len(),
                        ));
                        ui.push(GlyphButton::new(
                            &format!("mod:{sid}:{i}:del"),
                            "×",
                            "Убрать с панели",
                            free,
                        ));
                    });
                }
                if list.is_empty() {
                    ui.push(Label::new(&format!("mod:{sid}:empty"), "пусто").faint());
                }
                ui.separator();
            }
        });
        let mut absent = layout.absent();
        absent.push(RULE);
        ui.group(Group::column().gap(4.0), |ui| {
            ui.push(
                Label::new("group:absent", "добавить на панель")
                    .style(TextStyle::LABEL)
                    .muted(),
            );
            for name in absent {
                ui.group(Group::row().shrinkable().inset(0.0, 4.0).gap(8.0), |ui| {
                    let text = if name == RULE { "|  черта" } else { name };
                    ui.push(Label::new(&format!("mod:add:{name}:name"), text))
                        .spacer();
                    for side in Side::ALL {
                        ui.push(Button::new(
                            &format!("mod:add:{name}:{}", side.id()),
                            side.title(),
                        ));
                    }
                });
            }
        });
    }

    /// Плагины Alchemist.
    fn plugins_view(&self, ui: &mut Ui, snap: &Snapshot) {
        ui.group(Group::row().shrinkable().gap(16.0), |ui| {
            ui.spacer();
            if snap.wish.is_some() && snap.plugins_lock.is_none() {
                ui.push(Button::new("plugins:forget", "↺ Как в конфиге").label_style());
            }
            ui.push(Button::new("plugins:refresh", "Обновить").label_style());
        });
        let list = match &self.plugins {
            Plugins::Idle | Plugins::Loading => {
                ui.push(Label::new("plugins:wait", "Спрашиваю Alchemist…").faint());
                return;
            }
            Plugins::Down(why) => {
                ui.push(Label::new("plugins:down", "Alchemist не отвечает").faint());
                ui.push(
                    Label::new("plugins:why", why)
                        .style(TextStyle::LABEL)
                        .faint()
                        .shrink(),
                );
                return;
            }
            Plugins::Ready(list) => list,
        };
        // Показано то, что Alchemist применил на самом деле.
        for p in list {
            self.plugin_row(ui, p, list, snap);
        }
    }

    fn plugin_row(&self, ui: &mut Ui, p: &PluginInfo, shown: &[PluginInfo], snap: &Snapshot) {
        let lock = snap.plugins_lock.as_deref();
        let open = self.open_plugin.as_deref() == Some(&p.name);
        let id = format!("plugin:{}", p.name);
        let mut help: Vec<String> = [p.kind(), p.about.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect();
        let last = p.enabled && lists::is_last_layout(shown, &p.name);
        if !p.built {
            help.push(format!("собрать с фичей {}", p.name));
        } else if last {
            help.push(lists::Refusal::LastLayout.text().to_owned());
        }
        ui.group(Group::row().shrinkable().inset(0.0, 12.0).gap(16.0), |ui| {
            let mut name = Label::new(&format!("{id}:name"), &p.name).shrink();
            name.set_strong(p.enabled);
            let mut about = Label::new(&format!("{id}:help"), &help.join(" · ")).shrink();
            if p.built {
                about = about.muted();
            } else {
                name = name.faint();
                about = about.faint();
            }
            named(ui, self.narrow, (name, about), |ui| {
                if !p.built {
                    return;
                }
                if let Some(at) = lock {
                    ui.push(
                        Label::new(&format!("{id}:lock"), &format!("закреплено в {at}"))
                            .style(TextStyle::LABEL)
                            .faint(),
                    );
                }
                if p.enabled && !p.knobs.is_empty() {
                    let text = if open {
                        "Свернуть"
                    } else {
                        "Настроить"
                    };
                    ui.push(Button::new(&format!("plugin-open:{}", p.name), text).label_style());
                }
                if last || lock.is_some() {
                    let text = if p.enabled {
                        "включён"
                    } else {
                        "выключен"
                    };
                    ui.push(Locked::new(&format!("{id}:locked"), text, None));
                } else {
                    ui.push(Toggle::new(&id, &p.name, p.enabled));
                }
            });
        });
        ui.separator();
        if open && p.enabled {
            let inside = Group::column().shrinkable().inset(20.0, 0.0).gap(0.0);
            ui.group(inside, |ui| self.knobs_view(ui, snap, &p.name, &p.knobs));
        }
    }

    /// Спросить Alchemist. `after` — подождать (в потоке) и спросить, не
    /// стирая список: так выключатели покажут, что применилось.
    fn fetch_plugins(&mut self, shell: &mut Shell, after: Option<Duration>) {
        if after.is_none() {
            self.plugins = Plugins::Loading;
        }
        let sender = shell.sender();
        let spawned = std::thread::Builder::new()
            .name("settings-plugins".into())
            .spawn(move || {
                if let Some(delay) = after {
                    std::thread::sleep(delay);
                }
                let plugins = ask_plugins();
                let input = match &plugins {
                    Ok(_) => ask_input(),
                    Err(why) => Err(why.clone()),
                };
                let _ = sender.send(Box::new(PluginsReply(plugins, input)));
            });
        if let Err(e) = spawned {
            self.plugins = Plugins::Down(e.to_string());
        }
    }

    /// Щелчок по выключателю плагина: `plugins` в Соль Alchemist.
    fn toggle_plugin(&mut self, shell: &mut Shell, name: &str) {
        let Plugins::Ready(shown) = &self.plugins else {
            return;
        };
        self.status = match lists::toggled(shown, name) {
            Ok(list) => match &self.alchemist {
                Some(values) => match values.set("plugins", &list) {
                    Ok(()) => String::new(),
                    Err(e) => format!("не сохранить: {e}"),
                },
                None => "Соль недоступна".into(),
            },
            Err(refusal) => refusal.text().to_owned(),
        };
        self.fetch_plugins(shell, Some(RECHECK));
    }

    fn forget_plugins(&mut self, shell: &mut Shell) {
        self.status = match self.alchemist.as_ref().map(|v| v.forget("plugins")) {
            Some(Err(e)) => format!("не сбросить: {e}"),
            _ => String::new(),
        };
        self.fetch_plugins(shell, Some(RECHECK));
    }

    /// Кнопка порядка модулей панели.
    fn edit_modules(&mut self, id: &str) {
        let layout = Layout::from_roles(&load_roles(true));
        match lists::edit(id, &layout) {
            Some(Edit::Set(side, list)) => self.put(side.key(), json!(list)),
            Some(Edit::Forget(side)) => self.forget(side.key()),
            None => {}
        }
    }

    fn freeze_view(&self, ui: &mut Ui, freeze: &Result<String, String>) {
        match freeze {
            Ok(text) if text.trim().is_empty() => {
                ui.push(Label::new("freeze:empty", "В Соли пока ничего нет.").faint());
            }
            Ok(text) => {
                ui.row(|ui| {
                    ui.push(Label::new("freeze:hint", "Вставьте это в configuration.nix:").muted())
                        .spacer();
                    ui.push(
                        Label::new("freeze:indent", "отступ, в пробелах")
                            .style(TextStyle::LABEL)
                            .faint(),
                    );
                    let less = self.indent > 0;
                    ui.push(GlyphButton::new("freeze:less", "−", "Меньше отступ", less));
                    ui.push(
                        Label::new("freeze:indent-value", &self.indent.to_string())
                            .style(TextStyle::MONO)
                            .strong()
                            .reserve("00"),
                    );
                    let more = self.indent < INDENT_MAX;
                    ui.push(GlyphButton::new(
                        "freeze:more-indent",
                        "+",
                        "Больше отступ",
                        more,
                    ));
                });
                ui.group(
                    Group::column().card().outline().gap(2.0).padding(16.0),
                    |ui| {
                        let text = sal::indent(text, self.indent);
                        for (i, line) in text.lines().take(40).enumerate() {
                            let line = if line.is_empty() { " " } else { line };
                            ui.push(
                                Label::new(&format!("freeze:{i}"), line).style(TextStyle::MONO),
                            );
                        }
                        if text.lines().count() > 40 {
                            ui.push(Label::new("freeze:more", "…").muted());
                        }
                    },
                );
            }
            Err(e) => {
                ui.push(Label::new("freeze:error", &format!("Не получилось: {e}")).muted());
            }
        }
        ui.row(|ui| {
            if matches!(freeze, Ok(text) if !text.trim().is_empty()) {
                ui.push(Button::new("freeze:copy", "Скопировать"));
            }
            ui.push(Button::new("freeze:back", "Назад"));
        });
    }

    /// Что лежит в Соли обеих программ и системы, строками для configuration.nix.
    fn frozen(&self) -> Result<String, String> {
        let mut out = String::new();
        let values = self.values.as_ref().ok_or("Соль недоступна")?;
        for values in [Some(values), self.alchemist.as_ref(), self.system.as_ref()]
            .into_iter()
            .flatten()
        {
            let all = values.all().map_err(|e| e.to_string())?;
            // Без выборов `freeze` дал бы пустой набор: переносить нечего.
            if all.as_object().is_some_and(|all| all.is_empty()) {
                continue;
            }
            let text = values.freeze().map_err(|e| e.to_string())?;
            if !out.is_empty() && !text.is_empty() {
                out.push('\n');
            }
            out += &text;
        }
        Ok(out)
    }

    // Что делают ответы

    /// Перестроить окно на том же месте.
    fn sync(&mut self, shell: &mut Shell) {
        self.sync_as(shell, None);
    }

    /// Перестроить окно; `turn` — откуда и целиком ли сменилась страница:
    /// тогда — анимацией.
    fn sync_as(&mut self, shell: &mut Shell, turn: Option<(&str, bool)>) {
        #[cfg(feature = "settings-sound")]
        self.sound_follow(shell);
        let Some(window) = self.window else { return };
        let now = shell.now();
        if let Some(ui) = shell.ui(window) {
            let knobs: Vec<String> = (ui.ids())
                .filter(|id| {
                    [knobs::PREFIX, monitors::PREFIX, TEXT, "snd:", "power:"]
                        .iter()
                        .any(|prefix| id.starts_with(prefix))
                })
                .map(str::to_owned)
                .collect();
            let mut keep = Self::kept_ids();
            keep.extend(knobs.iter().map(String::as_str));
            #[cfg(feature = "pages")]
            if let Some((from, whole)) = turn {
                let page = mercurius::ui::Page {
                    group: CONTENT,
                    from,
                    whole,
                };
                return ui.rebuild_page(&keep, now, page, |ui| self.populate(ui));
            }
            #[cfg(not(feature = "pages"))]
            let _ = turn;
            ui.rebuild(&keep, now, |ui| self.populate(ui));
        }
    }

    /// Правая часть показывает другое (раздел, поиск, «Закрепить в Nix»):
    /// прокрутку — в начало. Пересборка из-за выбора её не трогает.
    fn new_page(&self, shell: &mut Shell, surface: SurfaceId) {
        if let Some(ui) = shell.ui(surface) {
            ui.scroll_reset(CONTENT);
        }
    }

    /// Что сейчас справа: раздел, поиск или «Закрепить в Nix».
    fn page(&self) -> (Section, bool, bool) {
        let searching = !self.query.trim().is_empty();
        (self.section, searching, self.freeze.is_some())
    }

    fn put(&mut self, key: &str, value: sal::Value) {
        let result = match &self.values {
            Some(values) => values.set(key, &value).map_err(|e| e.to_string()),
            None => Err("Соль недоступна".into()),
        };
        self.status = match result {
            Ok(()) => String::new(),
            Err(e) => format!("не сохранить: {e}"),
        };
    }

    fn forget(&mut self, key: &str) {
        let result = match &self.values {
            Some(values) => values.forget(key).map(|_| ()).map_err(|e| e.to_string()),
            None => Err("Соль недоступна".into()),
        };
        self.slid.clear();
        self.status = match result {
            Ok(()) => String::new(),
            Err(e) => format!("не сбросить: {e}"),
        };
    }

    fn reset_section(&mut self) {
        if self.section == Section::System {
            return self.forget_system();
        }
        if self.section == Section::Input {
            return self.forget_input();
        }
        if self.section == Section::Power {
            return self.forget_power();
        }
        if self.section == Section::Monitors {
            return self.forget_monitors();
        }
        for root in self.section.roots() {
            self.forget(&sal::key(&[root]));
        }
        if self.section == Section::Animations {
            let status = std::mem::take(&mut self.status);
            self.forget_in(Owner::Alchemist, Owner::Alchemist.root());
            if self.status.is_empty() {
                self.status = status;
            }
        }
        // Какие плагины включены и всё, что выбрано в их ручках.
        if self.section == Section::Plugins
            && let Plugins::Ready(list) = &self.plugins
        {
            let mut roots: Vec<String> = list.iter().map(|p| p.name.clone()).collect();
            roots.push("plugins".into());
            let mut failed = String::new();
            for root in roots {
                self.forget_in(Owner::Alchemist, &sal::key(&[&root]));
                if !self.status.is_empty() {
                    failed = std::mem::take(&mut self.status);
                }
            }
            self.knob_last = None;
            self.status = failed;
        }
    }

    /// Ответ выбора в строке. `true` — окно надо перестроить сразу.
    fn row_response(
        &mut self,
        shell: &mut Shell,
        surface: SurfaceId,
        id: &str,
        r: Response,
    ) -> bool {
        if let Some(rest) = id.strip_suffix(":forget") {
            if let Some(row) = find(rest) {
                for key in row.keys {
                    self.forget(key);
                }
            }
            return false;
        }
        if let Some(name) = id.strip_prefix("stage:") {
            if let Some(stage) = Stage::ALL.into_iter().find(|s| s.name() == name) {
                self.put("stage", stage.name().into());
            }
            return false;
        }
        let id = match id.strip_prefix(TEXT) {
            Some(field) => field.split_once('=').map_or(field, |(row, _)| row),
            None => id,
        };
        let Some(row) = find(id) else { return false };
        match (&row.control, r) {
            (Control::Font(kind), Response::Selected(i)) => {
                if let Some(name) = self.font_options(*kind).get(i) {
                    let default = match kind {
                        FontKind::Text => Theme::default().font.family,
                        FontKind::Mono => Theme::default().font.mono,
                        FontKind::Display => Theme::default().font.display,
                    };
                    self.put(row.keys[0], family_value(name, &default).into());
                }
            }
            (Control::Text, Response::Submitted(text)) => {
                self.put(row.keys[0], text.trim().into());
            }
            (Control::Range { min, max, step }, Response::Changed(v)) => {
                let n = snap(v, *min, *max, *step);
                if let Some(ui) = shell.ui(surface)
                    && let Some(label) = ui.get_mut::<Label>(&format!("{id}:value"))
                {
                    label.set_text(decimal(n));
                }
                if self.slid.insert(row.id, n) != Some(n) {
                    self.put(row.keys[0], n.into());
                }
            }
            (Control::Options(options), Response::Selected(i)) => {
                if let Some(option) = options.get(i) {
                    self.put(row.keys[0], option.value.into());
                }
            }
            (Control::Toggle, Response::Toggled(on)) => self.put(row.keys[0], on.into()),
            (Control::Slider { min, max }, Response::Changed(v)) => {
                let n = (*min as f64 + v * (*max - *min) as f64).round() as i64;
                let theme = shell.ui(surface).map(|ui| ui.theme.clone());
                if let Some(ui) = shell.ui(surface)
                    && let Some(label) = ui.get_mut::<Label>(&format!("{id}:value"))
                {
                    label.set_text(number(n as f64));
                }
                let same = theme
                    .as_ref()
                    .and_then(|t| theme_number(t, row.keys[0]))
                    .is_some_and(|now| now == n as f64);
                if !same && self.slid.insert(row.id, n as f64) != Some(n as f64) {
                    self.put(row.keys[0], n.into());
                }
            }
            (Control::Segments(segments), Response::Selected(i)) => {
                if let Some(segment) = segments.get(i) {
                    for (key, value) in segment.set {
                        self.put(key, (*value).into());
                    }
                }
            }
            _ => {}
        }
        false
    }
}

/// Больше стольких вариантов — выпадающим списком, а не кнопками в ряд.
const MOST_BUTTONS: usize = 4;

/// Кнопка раскрывает строки под собой: плагин, длинную группу, слой.
fn opens(id: &str) -> bool {
    ["plugin-open:", knobs::FOLD, animations::LAYER]
        .iter()
        .any(|prefix| id.starts_with(prefix))
}

/// Имя раздела в колонке слева.
fn nav_id(section: Section) -> String {
    format!("nav:{}", section.id())
}

/// Выпадающий список, который переживает пересборку: раскрытый остаётся
/// раскрытым, варианты и выбранное — новые.
fn push_select(
    ui: &mut Ui,
    id: &str,
    label: &str,
    options: Vec<SelectOption>,
    selected: Option<usize>,
) {
    ui.push_kept(Select::new(id, label, options.clone(), selected).width(CONTROL_W));
    if let Some(select) = ui.get_mut::<Select>(id) {
        select.set(options, selected);
    }
}

/// Выбор одного из `labels`: коротких немного — кнопками в ряд, иначе —
/// списком. Ответ у обоих один: `Selected`.
fn push_options(ui: &mut Ui, id: &str, label: &str, labels: &[&str], at: usize) {
    if labels.len() > MOST_BUTTONS {
        let options = labels.iter().map(|l| SelectOption::new(l)).collect();
        return push_select(ui, id, label, options, Some(at));
    }
    ui.push_kept(Choice::new(id, label, labels, at).quiet());
    animations::set_choice(ui, id, at);
}

/// Узкое ли окно (см. [`NARROW`]). Размера ещё нет — тот, что попросим.
fn is_narrow(ui: &Ui) -> bool {
    let width = match ui.size().0 {
        w if w > 0.0 => w,
        _ => f64::from(WIDTH),
    };
    width < NARROW * f64::from(ui.theme.font.size) / 13.0
}

/// Имя с пояснением и выбор. В широком окне выбор — справа от обоих, в узком
/// пояснение — под ними, во всю ширину строки.
fn named(ui: &mut Ui, narrow: bool, (name, help): (Label, Label), control: impl FnOnce(&mut Ui)) {
    if narrow {
        ui.group(Group::column().shrinkable().gap(4.0).grow(), |ui| {
            ui.group(Group::row().shrinkable(), |ui| {
                ui.push(name).spacer();
                control(ui);
            });
            ui.push(help);
        });
    } else {
        ui.group(Group::column().shrinkable().gap(2.0).grow(), |ui| {
            ui.push(name).push(help);
        });
        control(ui);
    }
}

impl Program for Settings {
    fn start(&mut self, shell: &mut Shell) {
        let mut ui = Ui::new(shell.theme().clone(), "Настройки")
            .sheet()
            .root(Group::row().gap(0.0).padding(0.0).align(Align::Stretch));
        self.populate(&mut ui);
        ui.construct("settings", "sign", shell.now());
        let spec = Spec::Window(WindowSpec {
            title: "Настройки".into(),
            app_id: "mercurius-settings".into(),
            width: WIDTH,
            height: 1180,
        });
        match shell.open(spec, ui) {
            Ok(id) => self.window = Some(id),
            Err(e) => {
                tracing::warn!("{e:#}");
                shell.exit();
                return;
            }
        }
        for values in [&self.values, &self.alchemist, &self.system]
            .into_iter()
            .flatten()
        {
            if let Ok(watch) = values.watch() {
                shell.watch(watch, SYNC);
            }
        }
    }

    fn response(&mut self, shell: &mut Shell, surface: SurfaceId, id: &str, response: Response) {
        // Поиск меняет страницу с каждой буквой: ему анимация мешала бы.
        let page = (id != "search").then(|| self.page());
        let from = id.to_owned();
        let rebuild = match (id, response) {
            ("", Response::ThemeChanged) => true,
            ("search", Response::Edited(text)) => {
                self.query = text;
                self.freeze = None;
                self.new_page(shell, surface);
                // Ручки плагинов тоже ищутся: спросить, если ещё не.
                if !self.query.trim().is_empty() && matches!(self.plugins, Plugins::Idle) {
                    self.fetch_plugins(shell, None);
                }
                if !self.query.trim().is_empty()
                    && matches!(self.monitors.known, monitors::Known::Idle)
                {
                    self.fetch_monitors(shell, None);
                }
                // Найденная строка — в виду (её имя или пояснение стадии).
                if !self.query.trim().is_empty()
                    && let Some(row) = filter(&self.query).first()
                    && let Some(ui) = shell.ui(surface)
                {
                    ui.scroll_into_view(&rows::anchor(row));
                }
                true
            }
            ("reset", Response::Clicked) => {
                self.reset_section();
                false
            }
            ("freeze", Response::Clicked) => {
                self.new_page(shell, surface);
                self.freeze = Some(self.frozen());
                true
            }
            ("freeze:copy", Response::Clicked) => {
                if let Some(Ok(text)) = &self.freeze {
                    shell.copy_text(sal::indent(text, self.indent));
                    self.status = "Скопировано".into();
                }
                true
            }
            ("freeze:less" | "freeze:more-indent", Response::Clicked) => {
                self.indent = if id == "freeze:less" {
                    self.indent.saturating_sub(INDENT_STEP)
                } else {
                    (self.indent + INDENT_STEP).min(INDENT_MAX)
                };
                if let Some(Err(e)) =
                    (self.memory.as_ref()).map(|memory| memory.set(INDENT, &self.indent))
                {
                    self.status = format!("отступ не запомнить: {e}");
                }
                true
            }
            ("freeze:back", Response::Clicked) => {
                self.new_page(shell, surface);
                self.freeze = None;
                self.status.clear();
                true
            }
            ("plugins:refresh", Response::Clicked) => {
                self.fetch_plugins(shell, None);
                true
            }
            ("plugins:forget", Response::Clicked) => {
                self.forget_plugins(shell);
                true
            }
            (id, Response::Toggled(_)) if id.starts_with("plugin:") => {
                self.toggle_plugin(shell, &id["plugin:".len()..]);
                true
            }
            (id, Response::Clicked) if id.starts_with("plugin-open:") => {
                let name = &id["plugin-open:".len()..];
                self.open_plugin =
                    (self.open_plugin.as_deref() != Some(name)).then(|| name.to_owned());
                true
            }
            #[cfg(feature = "settings-rebuild")]
            (id, Response::Clicked) if id.starts_with("rebuild:") => self.rebuild_click(shell, id),
            (id, Response::Clicked) if id.starts_with(knobs::FOLD) => {
                let group = &id[knobs::FOLD.len()..];
                if !self.unfolded.remove(group) {
                    self.unfolded.insert(group.to_owned());
                }
                true
            }
            (id, response) if id.starts_with(monitors::PREFIX) => {
                self.monitors_response(shell, id, response)
            }
            #[cfg(feature = "settings-sound")]
            (id, response) if id.starts_with(sound::PREFIX) => {
                self.sound_response(shell, surface, id, response)
            }
            #[cfg(feature = "settings-power")]
            (power::PROFILE, response) => self.power_response(shell, &response),
            (id, response) if id.starts_with(knobs::PREFIX) => {
                self.knob_response(shell, surface, id, response)
            }
            (id, Response::Clicked) if id.starts_with("mod:") => {
                self.edit_modules(id);
                true
            }
            (id, Response::Clicked) if id.starts_with("nav:") => {
                if let Some(section) = Section::from_id(&id["nav:".len()..]) {
                    self.new_page(shell, surface);
                    self.section = section;
                    #[cfg(feature = "settings-rebuild")]
                    if section == Section::System {
                        self.rebuild_attach(shell);
                    }
                    if matches!(
                        section,
                        Section::Plugins | Section::Input | Section::Power | Section::Animations
                    ) && matches!(self.plugins, Plugins::Idle)
                    {
                        self.fetch_plugins(shell, None);
                    }
                    #[cfg(feature = "settings-power")]
                    self.power_opened(shell);
                    if section == Section::Monitors {
                        self.fetch_monitors(shell, None);
                    }
                    if section == Section::Animations {
                        self.fetch_animations(shell);
                    }
                    self.freeze = None;
                    self.status.clear();
                    if !self.query.is_empty() {
                        self.query.clear();
                        if let Some(search) = shell
                            .ui(surface)
                            .and_then(|ui| ui.get_mut::<TextInput>("search"))
                        {
                            search.set_text("");
                        }
                    }
                }
                true
            }
            (id, response) => match self.animations_response(shell, surface, id, &response) {
                Some(rebuild) => rebuild,
                None => self.row_response(shell, surface, id, response),
            },
        };
        if rebuild {
            let turn = match page {
                Some(before) if before != self.page() => Some((from.as_str(), true)),
                Some(_) if opens(&from) => Some((from.as_str(), false)),
                _ => None,
            };
            self.sync_as(shell, turn);
        }
    }

    fn key(&mut self, shell: &mut Shell, surface: SurfaceId, key: &Key) -> bool {
        // Раскрытый список: клавиши — ему, и Escape тоже.
        if shell.peek(surface).is_some_and(|ui| ui.has_popup()) {
            return false;
        }
        let now = shell.now();
        let focused_search = shell
            .peek(surface)
            .is_some_and(|ui| ui.focused_id() == Some("search"));
        if key.typed() == Some("/") && !focused_search {
            if let Some(ui) = shell.ui(surface) {
                ui.focus_widget("search", now);
            }
            return true;
        }
        if self.query.is_empty()
            && self.freeze.is_none()
            && self.animations_key(shell, surface, key, now)
        {
            return true;
        }
        if key.name == KeyName::Escape && !self.query.is_empty() {
            self.new_page(shell, surface);
            self.query.clear();
            if let Some(search) = shell
                .ui(surface)
                .and_then(|ui| ui.get_mut::<TextInput>("search"))
            {
                search.set_text("");
            }
            self.sync(shell);
            return true;
        }
        false
    }

    fn message(&mut self, shell: &mut Shell, message: Box<dyn std::any::Any + Send>) {
        #[cfg(feature = "settings-rebuild")]
        let message = match message.downcast::<rebuild::Reply>() {
            Ok(reply) => return self.rebuild_reply(shell, *reply),
            Err(message) => message,
        };
        #[cfg(feature = "settings-sound")]
        let message = match message.downcast::<sound::News>() {
            Ok(news) => return self.sound_news(shell, *news),
            Err(message) => message,
        };
        #[cfg(feature = "settings-sound")]
        let message = match message.downcast::<sound::Level>() {
            Ok(level) => return self.sound_level(shell, *level),
            Err(message) => message,
        };
        #[cfg(feature = "settings-power")]
        let message = match message.downcast::<power::Reply>() {
            Ok(reply) => {
                self.power_reply(*reply);
                return self.sync(shell);
            }
            Err(message) => message,
        };
        let message = match message.downcast::<monitors::Reply>() {
            Ok(reply) => {
                self.monitors_reply(*reply);
                return self.sync(shell);
            }
            Err(message) => message,
        };
        match message.downcast::<PluginsReply>() {
            Ok(reply) => {
                self.input_knobs = reply.1;
                self.plugins = match reply.0 {
                    Ok(list) => Plugins::Ready(list),
                    Err(why) => Plugins::Down(why),
                };
            }
            Err(message) => {
                let Ok(reply) = message.downcast::<animations::Reply>() else {
                    return;
                };
                self.animations_reply(reply.0);
            }
        }
        self.sync(shell);
    }

    /// Содержимое меняется только на границе узкого и широкого.
    fn resized(&mut self, shell: &mut Shell, surface: SurfaceId) {
        if shell.peek(surface).is_some_and(|ui| is_narrow(ui)) != self.narrow {
            self.sync(shell);
        }
    }

    fn closed(&mut self, shell: &mut Shell, _: SurfaceId) {
        // Режим не подтвердили: прежний.
        self.end_trial();
        shell.exit();
    }

    fn watched(&mut self, shell: &mut Shell, _: u64) {
        if !self.sync_pending {
            self.sync_pending = true;
            shell.after(SYNC_DELAY, SYNC);
        }
        // Соль или конфиг поменяли не здесь: мониторы могли стать другими.
        if self.section == Section::Monitors {
            self.fetch_monitors(shell, Some(RECHECK));
        }
    }

    fn timer(&mut self, shell: &mut Shell, token: u64) {
        if token == SYNC {
            self.sync_pending = false;
            self.sync(shell);
        }
        #[cfg(feature = "settings-sound")]
        if token == SOUND && self.sound_tick(shell) {
            self.sync(shell);
        }
        if token == TICK {
            self.trial_tick(shell);
            self.sync(shell);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mercurius::widget::{Input, Scroll};
    use vello_cpu::kurbo::Point;

    /// Ни один виджет не выходит за окно такой ширины.
    fn assert_fits(width: f64, height: f64) {
        let mut settings = Settings::new(None);
        settings.values = None;
        settings.alchemist = None;
        settings.system = None;
        let root = Group::row().gap(0.0).padding(0.0).align(Align::Stretch);
        let mut ui = Ui::new(Theme::default(), "test").root(root);
        ui.resize(width, height);
        settings.populate(&mut ui);
        let tree = ui.access_tree(Duration::ZERO);
        let mut seen = 0;
        for (_, node) in &tree.nodes {
            let Some(b) = node.bounds() else { continue };
            seen += 1;
            let what = format!("{:?} {:?} {:?}", node.role(), node.label(), node.value());
            assert!(
                b.x0 >= -0.5 && b.x1 <= width + 0.5,
                "{what}: {b:?} при {width}"
            );
            assert!(b.y1 <= height + 0.5, "{what}: {b:?} по высоте {height}");
        }
        assert!(seen > 20, "виджетов должно быть много, а их {seen}");
    }

    /// Узел диктора с этим именем или текстом: где он сейчас.
    fn bounds_of(ui: &mut Ui, label: &str, now: Duration) -> accesskit::Rect {
        let tree = ui.access_tree(now);
        let node =
            (tree.nodes.iter()).find(|(_, n)| n.label() == Some(label) || n.value() == Some(label));
        node.and_then(|(_, n)| n.bounds())
            .unwrap_or_else(|| panic!("нет «{label}»"))
    }

    #[test]
    fn long_section_scrolls_to_its_end_and_the_sidebar_stays() {
        let mut settings = Settings::new(None);
        settings.values = None;
        settings.alchemist = None;
        settings.system = None;
        settings.section = Section::Bar;
        let root = Group::row().gap(0.0).padding(0.0).align(Align::Stretch);
        let mut ui = Ui::new(Theme::default(), "test").root(root);
        settings.populate(&mut ui);
        let (w, h) = (1280.0, 720.0);
        ui.resize(w, h);
        let end = "кнопки «Сохранить» нет · всё применяется сразу";
        let t = Duration::ZERO;
        assert!(bounds_of(&mut ui, end, t).y0 > h, "раздел выше окна");
        let nav = bounds_of(&mut ui, "Панель", t);
        // Колесо над правой частью — до самого низа раздела.
        ui.pointer(Input::Enter(Point::new(w - 100.0, h / 2.0)), t);
        for i in 0..200 {
            ui.pointer(
                Input::Scroll(Scroll::wheel(1.0)),
                t + Duration::from_millis(i),
            );
        }
        let later = Duration::from_secs(5);
        let last = bounds_of(&mut ui, end, later);
        assert!(last.y0 >= 0.0 && last.y1 <= h, "{last:?}");
        assert_eq!(
            bounds_of(&mut ui, "Панель", later),
            nav,
            "колонка слева стоит"
        );
        // Пересборка от выбора не дёргает прокрутку, смена раздела — в начало.
        let scrolled = ui.scrolled(CONTENT);
        assert!(scrolled > 0.0);
        ui.rebuild(&Settings::kept_ids(), later, |ui| settings.populate(ui));
        assert_eq!(ui.scrolled(CONTENT), scrolled);
        ui.scroll_reset(CONTENT);
        settings.section = Section::Look;
        ui.rebuild(&Settings::kept_ids(), later, |ui| settings.populate(ui));
        assert_eq!(ui.scrolled(CONTENT), 0.0);
    }

    /// Колонка слева не ходит по ширине от того, что справа.
    #[test]
    fn sidebar_keeps_its_width() {
        let mut settings = Settings::new(None);
        settings.values = None;
        settings.alchemist = None;
        settings.system = None;
        let root = Group::row().gap(0.0).padding(0.0).align(Align::Stretch);
        let mut ui = Ui::new(Theme::default(), "test").root(root);
        settings.populate(&mut ui);
        for (width, edge) in [(1300.0, 340.0 - 24.0), (960.0, 250.0 - 20.0)] {
            ui.resize(width, 720.0);
            let mut widths = Vec::new();
            for section in Section::ALL {
                settings.section = section;
                ui.rebuild(&Settings::kept_ids(), Duration::ZERO, |ui| {
                    settings.populate(ui)
                });
                widths.push(bounds_of(&mut ui, "Плагины", Duration::ZERO).x1);
            }
            assert!(widths.iter().all(|w| *w == edge), "{widths:?}");
        }
    }

    /// В узком окне слой раскрыт под своей строкой, в широком — сбоку;
    /// свёрнутый показывает только список.
    #[test]
    fn narrow_window_opens_the_layer_in_the_list() {
        let mut settings = Settings::new(None);
        settings.values = None;
        settings.alchemist = None;
        settings.system = None;
        settings.section = Section::Animations;
        let root = Group::row().gap(0.0).padding(0.0).align(Align::Stretch);
        let mut ui = Ui::new(Theme::default(), "test").root(root);
        let t = Duration::ZERO;
        let mut at = |settings: &mut Settings, width: f64| {
            ui.resize(width, 1180.0);
            ui.rebuild(&Settings::kept_ids(), t, |ui| settings.populate(ui));
            let tree = ui.access_tree(t);
            let find = |label: &str| {
                (tree.nodes.iter())
                    .find(|(_, n)| n.label() == Some(label))
                    .and_then(|(_, n)| n.bounds())
            };
            (
                find("Общее").unwrap(),
                find("Проиграть анимацию"),
                find("Кнопка").unwrap(),
            )
        };
        let (row, view, next) = at(&mut settings, 1600.0);
        assert!(view.unwrap().x0 > row.x1, "сбоку");
        assert!(next.y0 - row.y1 < 10.0);
        let (row, view, next) = at(&mut settings, 960.0);
        let view = view.unwrap();
        assert!(row.y1 < view.y0 && view.y1 < next.y0, "между строками");
        settings.animations.fold(true);
        let (row, view, next) = at(&mut settings, 960.0);
        assert!(view.is_none() && next.y0 - row.y1 < 10.0);
        assert!(at(&mut settings, 1600.0).1.is_some(), "в широком — всегда");
    }

    #[test]
    fn freeze_joins_both_programs() {
        let dir = std::env::temp_dir().join(format!("mercurius-freeze-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut settings = Settings::new(None);
        settings.values = sal::Values::in_dir("mercurius", dir.join("sal")).ok();
        settings.alchemist = sal::Values::in_dir("alchemist", dir.join("sal")).ok();
        settings.system = None;
        assert_eq!(settings.frozen(), Ok(String::new()));
        let alchemist = settings.alchemist.as_ref().unwrap();
        alchemist.set("animations.open.duration", &340).unwrap();
        let only = settings.frozen().unwrap();
        assert!(only.starts_with("custom.alchemist.settings"), "{only}");
        settings.put("font.size", 14.into());
        let both = settings.frozen().unwrap();
        assert!(both.contains("custom.mercurius.settings"), "{both}");
        assert!(both.contains("custom.alchemist.settings"), "{both}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn content_fits_any_window_width() {
        for width in [1600.0, 1268.0, 1100.0, 900.0] {
            // Высота — весь раздел без прокрутки; в узком окне стадии в два
            // ряда, он выше.
            assert_fits(width, if width < NARROW { 2900.0 } else { 2600.0 });
        }
    }

    /// Ручки всех видов, с самыми длинными подписями.
    fn sample_knobs() -> Vec<knobs::KnobInfo> {
        knobs::parse(vec![
            json!({"key": "on", "name": "Прятать при смене стола", "kind": "toggle", "default": true}),
            json!({"key": "gap", "group": "размеры", "name": "Погасить мониторы",
                "help": "Через сколько; 0 — никогда", "default": 600,
                "kind": {"number": {"min": 0.0, "max": 3600.0, "step": 30.0, "unit": "мс"}}}),
            json!({"key": "scope", "name": "Какие окна", "help": "Если сочетание не говорит само",
                "default": "all", "kind": {"choice": [["все", "all"], ["монитор", "monitor"],
                ["стол", "workspace"], ["программа", "app"]]}}),
            json!({"key": "ink", "group": "цвета", "name": "Подпись в фокусе",
                "help": "Пусто — из темы", "kind": "color"}),
            json!({"key": "cmd", "name": "Чем блокировать", "help": "Команда; применить — Enter",
                "kind": "text", "default": "mercurius lock"}),
            json!({"key": "a.enable", "group": "программы · графика и звук", "fold": true,
                "name": "Редактор", "kind": "toggle", "default": true}),
            json!({"key": "parts", "name": "Что показывать в подписи окна", "min": 1,
                "help": "Хотя бы одно", "default": ["title"],
                "kind": {"flags": [["заголовок окна, как его называет сама программа", "title"],
                ["название программы из её файла запуска", "app"],
                ["номер рабочего стола и имя монитора", "place"]]}}),
        ])
    }

    /// Ручки `[input]`, в том числе без значения («само»).
    fn input_knobs() -> Vec<knobs::KnobInfo> {
        let pick = json!({"choice": [["ускорение", "adaptive"], ["ровно", "flat"]]});
        let speed = json!({"number": {"min": -1.0, "max": 1.0, "step": 0.05}});
        knobs::parse(vec![
            json!({"key": "xkb-layout", "group": "клавиатура", "name": "Раскладки",
                "help": "Через запятую: us,ru", "kind": "text", "config": "us,ru"}),
            json!({"key": "modifier", "name": "Клавиша Mod", "config": "auto",
                "help": "auto — Super, во вложенном окне Alt",
                "kind": {"choice": [["auto", "auto"], ["Super", "super"], ["Alt", "alt"],
                ["Ctrl", "ctrl"]]}}),
            json!({"key": "mouse.accel-profile", "group": "мышь", "name": "Ускорение",
                "kind": pick}),
            json!({"key": "mouse.accel-speed", "group": "мышь", "name": "Скорость",
                "help": "От -1 (медленно) до 1 (быстро)", "kind": speed}),
            json!({"key": "touchpad.tap", "group": "тачпад", "name": "Касание — щелчок",
                "help": "Тап вместо нажатия", "kind": "toggle"}),
        ])
    }

    #[test]
    fn search_finds_knobs_of_the_system_and_of_plugins() {
        let mut settings = Settings::new(None);
        settings.system_knobs = Some(sample_knobs());
        settings.plugins = Plugins::Ready(vec![PluginInfo {
            name: "frames".into(),
            about: String::new(),
            built: true,
            enabled: true,
            layout: false,
            extension: true,
            knobs: sample_knobs(),
        }]);
        settings.query = "ПРОГРАММА".into();
        let found = settings.found_knobs();
        let from: Vec<&str> = found.iter().map(|(title, ..)| *title).collect();
        assert_eq!(from, ["Система", "frames"]);
        settings.input_knobs = Ok(input_knobs());
        settings.query = "касание".into();
        let found = settings.found_knobs();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].0, found[0].1), ("Клавиши и мышь", "input"));
        settings.query = "такого нет".into();
        assert!(settings.found_knobs().is_empty());
    }

    #[test]
    fn every_section_fits_the_window() {
        for (section, query) in (Section::ALL.map(|s| (s, "")).into_iter()).chain([
            (Section::Look, "подпис"),
            (Section::Look, "окн"),
            (Section::Look, "масштаб"),
            (Section::Look, "громкость"),
        ]) {
            let mut settings = Settings::new(None);
            settings.values = None;
            settings.alchemist = None;
            settings.system = None;
            settings.section = section;
            settings.query = query.into();
            settings.system_knobs = Some(sample_knobs());
            let layer = |name: &str| json!({"name": name, "about": "окно", "base": {"duration": 280}, "config": {}});
            let windows = motion::parse_windows(&json!({
                "config-slide": "vertical",
                "layers": [layer("default"), layer("open"), layer("workspace")],
            }));
            settings.animations_reply(windows);
            settings.plugins = Plugins::Ready(vec![
                PluginInfo {
                    name: "scrolling".into(),
                    about: "Прокрутка окон по ленте".into(),
                    built: true,
                    enabled: true,
                    layout: true,
                    extension: false,
                    knobs: sample_knobs(),
                },
                PluginInfo {
                    name: "gaps".into(),
                    about: String::new(),
                    built: false,
                    enabled: false,
                    layout: false,
                    extension: false,
                    knobs: Vec::new(),
                },
            ]);
            if let Plugins::Ready(list) = &mut settings.plugins {
                let mut idle = list[0].clone();
                idle.name = power::PLUGIN.into();
                list.push(idle);
            }
            #[cfg(feature = "settings-power")]
            {
                settings.power = power::tests::sample();
            }
            settings.open_plugin = Some("scrolling".into());
            settings.input_knobs = Ok(input_knobs());
            settings.monitors.known = monitors::tests::sample();
            #[cfg(feature = "settings-sound")]
            {
                settings.sound = sound::tests::sample();
            }
            let root = Group::row().gap(0.0).padding(0.0).align(Align::Stretch);
            let mut ui = Ui::new(Theme::default(), "test").root(root);
            // Последние — половина экрана 1920 и ещё уже.
            for width in [1600.0, NARROW, 1100.0, 960.0, 880.0] {
                ui.resize(width, 1180.0);
                ui.rebuild(&Settings::kept_ids(), Duration::ZERO, |ui| {
                    settings.populate(ui)
                });
                let nodes = ui.access_tree(Duration::ZERO).nodes;
                let leaves: Vec<_> = (nodes.iter())
                    .filter(|(_, n)| n.children().is_empty())
                    .filter_map(|(_, n)| Some((n, n.bounds()?)))
                    .collect();
                for (i, (node, a)) in leaves.iter().enumerate() {
                    for (other, b) in &leaves[i + 1..] {
                        let w = a.x1.min(b.x1) - a.x0.max(b.x0);
                        let h = a.y1.min(b.y1) - a.y0.max(b.y0);
                        assert!(
                            w <= 0.5 || h <= 0.5,
                            "{section:?} «{query}» при {width}: {:?}{:?} лежит на {:?}{:?}",
                            node.label(),
                            node.value(),
                            other.label(),
                            other.value()
                        );
                    }
                }
                for (_, node) in &nodes {
                    let Some(b) = node.bounds() else { continue };
                    assert!(
                        b.x0 >= -0.5 && b.x1 <= width + 0.5,
                        "{section:?} {:?}: {b:?} при {width}",
                        node.label()
                    );
                }
            }
        }
    }
}
