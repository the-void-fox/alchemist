//! «Построение»: окно появляется, как чертёж. От начала (середина, угол или
//! сторона соседа) к краям будущего окна идут бледные пунктирные линии, окно
//! проявляется вслед за ними, линии стираются. Так же появляются программы
//! Mercurius (`[appear] = "construct"`), но там рисуют они сами, а окно любой
//! программы — композитор.
//!
//! Здесь — что и когда; линии и время — в `plan`, вид — в `lines.glsl`.

mod plan;

use std::collections::HashMap;

use alchemist_api::{
    Color, Core, Effect, Extension, Knob, Opened, Plugin, Rect, Settings, Subject, Transition,
    WindowId, WindowInfo, WorkspaceId,
};
use mercurius::theme::{Theme, ThemeSource};
use plan::Pen;
use serde::{Deserialize, Serialize};
use transmutatio::{Curve, Named};

pub static PLUGIN: Plugin = Plugin::new(
    "construct",
    "«Построение»: окна появляются по чертёжным линиям",
)
.with_extension(new)
.with_rule_keys(&["construct"])
.with_knobs(KNOBS, || Settings::of(&Config::default()));

/// Время шага: мс.
const TIME: (f64, f64, f64) = (0.0, 2000.0, 20.0);

/// Что меняют в приложении настроек.
const KNOBS: &[Knob] = &[
    Knob::toggle("window", "Окна", "Появляются построением").group("что строится"),
    Knob::toggle("close", "Закрытие", "Тем же путём обратно").group("что строится"),
    Knob::choice(
        "origin",
        "Откуда линии",
        "Нет соседа — из середины",
        &[
            ("середина", "center"),
            ("угол", "corner"),
            ("сосед", "neighbor"),
        ],
    )
    .group("что строится"),
    Knob::number("width", "Толщина", "", (0.0, 6.0, 0.5), "").group("линии"),
    Knob::number("dash", "Штрих", "0 — сплошная", (0.0, 40.0, 1.0), "").group("линии"),
    Knob::number("gap", "Пробел", "0 — сплошная", (0.0, 40.0, 1.0), "").group("линии"),
    Knob::number("opacity", "Насколько видны", "", (0.0, 1.0, 0.05), "").group("линии"),
    Knob::number("overshoot", "За углы", "Насколько", (0.0, 80.0, 2.0), "").group("линии"),
    Knob::color("color", "Цвет", "Пусто — текст темы").group("линии"),
    Knob::number(
        "soft",
        "Мягкий край",
        "У окна, пока проявляется",
        (0.0, 1.0, 0.05),
        "",
    )
    .group("линии"),
    Knob::number("lines-time", "Линии", "Идут к краям", TIME, "мс").group("время"),
    Knob::number("window-time", "Окно", "Догоняет линии", TIME, "мс").group("время"),
    Knob::number("erase-time", "Стирание", "", TIME, "мс").group("время"),
    Knob::number("close-time", "Закрытие", "Всего", TIME, "мс").group("время"),
];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Origin {
    Center,
    Corner,
    Neighbor,
}

/// Таблица `[construct]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    window: bool,
    close: bool,
    origin: Origin,
    /// Чьи окна строятся сами (app-id): дважды незачем.
    skip: Vec<String>,
    width: f32,
    dash: f32,
    gap: f32,
    opacity: f32,
    overshoot: f32,
    soft: f32,
    lines_time: u32,
    window_time: u32,
    erase_time: u32,
    close_time: u32,
    curve: Curve,
    /// Без своего — цвет текста темы.
    color: Option<Color>,
}

impl Default for Config {
    fn default() -> Self {
        // Линии и время — как `[construct]` и `construct.*` темы Mercurius.
        Self {
            // Окна по умолчанию появляются как раньше.
            window: false,
            close: false,
            origin: Origin::Center,
            skip: vec!["mercurius-settings".into()],
            width: 1.0,
            dash: 4.0,
            gap: 5.0,
            opacity: 0.3,
            overshoot: 14.0,
            soft: 0.3,
            lines_time: 420,
            window_time: 170,
            erase_time: 260,
            close_time: 260,
            curve: Curve::Named(Named::EaseOutCubic),
            color: None,
        }
    }
}

fn parse(settings: &Settings) -> Result<Config, String> {
    let config: Config = settings.parse()?;
    for (name, value, max) in [
        ("width", config.width, 20.0),
        ("dash", config.dash, 500.0),
        ("gap", config.gap, 500.0),
        ("opacity", config.opacity, 1.0),
        ("overshoot", config.overshoot, 500.0),
        ("soft", config.soft, 2.0),
    ] {
        if !(0.0..=max).contains(&value) {
            return Err(format!("{name} = {value}: нужно от 0 до {max}"));
        }
    }
    for (name, value) in [
        ("lines-time", config.lines_time),
        ("window-time", config.window_time),
        ("erase-time", config.erase_time),
        ("close-time", config.close_time),
    ] {
        if value > 10_000 {
            return Err(format!("{name} = {value}: нужно до 10000 мс"));
        }
    }
    Ok(config)
}

fn new(settings: &Settings) -> Result<Box<dyn Extension>, String> {
    let source = ThemeSource::new(None);
    let theme = source.load().unwrap_or_default();
    Ok(Box::new(Construct {
        config: parse(settings)?,
        table: settings.clone(),
        source,
        theme,
        windows: HashMap::new(),
    }))
}

struct Construct {
    config: Config,
    /// Таблица, как она в конфиге: поверх неё ложатся правила окон.
    table: Settings,
    source: ThemeSource,
    theme: Theme,
    /// Окна со своим `construct` в `[[rules]]`.
    windows: HashMap<WindowId, Config>,
}

impl Construct {
    /// Правило окна: `construct = false`, `true` или таблица — свои значения
    /// ключей `[construct]`.
    fn own(&self, rules: &Settings) -> Option<Config> {
        let own = match rules.table().get("construct")? {
            toml::Value::Boolean(on) => toml::Table::from_iter([("window".into(), (*on).into())]),
            toml::Value::Table(own) => {
                // Своя таблица без `window` — значит, строится.
                let mut table = toml::Table::from_iter([("window".into(), true.into())]);
                table.extend(own.clone());
                table
            }
            _ => return None,
        };
        let mut table = self.table.table().clone();
        table.extend(own);
        // Негодное правило — как у всех.
        parse(&Settings::new(table)).ok()
    }

    fn pen(&self, config: &Config) -> Pen {
        let text = || self.theme.colors.text.0.map(|c| f32::from(c) / 255.0);
        Pen {
            width: config.width,
            dash: config.dash,
            gap: config.gap,
            opacity: if config.width > 0.0 {
                config.opacity
            } else {
                0.0
            },
            overshoot: config.overshoot,
            soft: config.soft,
            ink: config.color.map_or_else(text, |c| c.0),
            lines: config.lines_time as f32,
            items: config.window_time as f32,
            erase: config.erase_time as f32,
            curve: config.curve,
        }
    }
}

/// Точка, от которой идут линии.
fn start(origin: Origin, plate: Rect, neighbor: Option<Rect>) -> [f32; 2] {
    let center = plate.center();
    let center = [center.x as f32, center.y as f32];
    match (origin, neighbor) {
        (Origin::Corner, _) => [plate.x as f32, plate.y as f32],
        // Ближняя к соседу точка: на стороне окна, обращённой к нему.
        (Origin::Neighbor, Some(n)) => {
            let from = n.center();
            let near = |v: i32, at: i32, size: i32| v.clamp(at, at + size.max(0)) as f32;
            [
                near(from.x, plate.x, plate.w),
                near(from.y, plate.y, plate.h),
            ]
        }
        _ => center,
    }
}

impl Extension for Construct {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        self.config = parse(settings)?;
        self.table = settings.clone();
        Ok(())
    }

    fn action(&mut self, _name: &str, _args: &str, _core: &mut dyn Core) {}

    fn started(&mut self, core: &mut dyn Core) {
        for path in self.source.paths() {
            core.watch_file(&path);
        }
    }

    fn file_changed(&mut self, _core: &mut dyn Core) {
        // Тема с ошибкой — остаётся прежняя.
        if let Ok(theme) = self.source.load() {
            self.theme = theme;
        }
    }

    fn window_opened(&mut self, window: &WindowInfo, rules: &Settings, _: &mut dyn Core) -> Opened {
        if let Some(own) = self.own(rules) {
            self.windows.insert(window.id, own);
        }
        Opened::default()
    }

    fn window_left(&mut self, id: WindowId, _from: WorkspaceId, gone: bool, _: &mut dyn Core) {
        if gone {
            self.windows.remove(&id);
        }
    }

    fn transition(&mut self, t: &Transition) -> Option<Effect> {
        let Subject::Window(id) = t.subject else {
            return None;
        };
        let config = match self.windows.get(&id) {
            // Своё правило главнее.
            Some(own) => own,
            None if self.config.skip.contains(&t.name) => return None,
            None => &self.config,
        };
        if !config.window || !(t.opening || config.close) {
            return None;
        }
        let plate = *t.plates.first()?;
        let pen = self.pen(config);
        let length = pen.length();
        // Закрыли, пока было пусто: уводить нечего.
        if t.interrupted
            .is_some_and(|i| i.as_secs_f32() * 2000.0 < length)
        {
            return None;
        }
        let gone = t.elapsed.as_secs_f32() * 1000.0;
        let at = if t.opening {
            gone
        } else {
            // То же обратно, за своё время.
            let time = config.close_time as f32;
            if gone >= time {
                return None;
            }
            length * (1.0 - gone / time)
        };
        if at >= length && t.opening {
            return None;
        }
        Some(plan::frame(
            at,
            start(config.origin, plate, t.source),
            plate,
            &pen,
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use alchemist_api::Size;

    use super::*;

    const PLATE: Rect = Rect::new(968, 52, 936, 1012);

    fn table(text: &str) -> Settings {
        Settings::new(toml::from_str(text).unwrap())
    }

    fn construct(text: &str) -> Construct {
        Construct {
            config: parse(&table(text)).unwrap(),
            table: table(text),
            source: ThemeSource::new(None),
            theme: Theme::default(),
            windows: HashMap::new(),
        }
    }

    fn seen(subject: Subject) -> Transition {
        Transition {
            subject,
            name: "test".into(),
            opening: true,
            rect: PLATE,
            plates: vec![PLATE],
            declared: true,
            source: None,
            monitor: Size::new(1920, 1080),
            interrupted: None,
            elapsed: Duration::from_millis(100),
        }
    }

    #[test]
    fn only_windows_and_only_when_asked() {
        let window = seen(Subject::Window(WindowId(1)));
        assert!(construct("").transition(&window).is_none());
        let mut on = construct("window = true");
        assert!(on.transition(&window).is_some());
        assert!(on.transition(&seen(Subject::Layer)).is_none());
        let settings = Transition {
            name: "mercurius-settings".into(),
            ..window.clone()
        };
        assert!(on.transition(&settings).is_none(), "строится само");
        let late = Transition {
            elapsed: Duration::from_millis(680),
            ..window.clone()
        };
        assert!(on.transition(&late).is_none());
        // Закрытие — отдельно.
        let closing = Transition {
            opening: false,
            ..window
        };
        assert!(on.transition(&closing).is_none());
        let mut both = construct("window = true\nclose = true");
        assert!(both.transition(&closing).is_some());
    }

    #[test]
    fn one_window_has_its_own_lines() {
        let mut c = construct("dash = 9");
        let id = WindowId(7);
        let own = c.own(&table("construct = { width = 2, lines-time = 900 }"));
        let own = own.unwrap();
        assert!(own.window);
        assert_eq!((own.width, own.lines_time, own.dash), (2.0, 900, 9.0));
        c.windows.insert(id, own);
        assert!(c.transition(&seen(Subject::Window(id))).is_some());
        assert!(c.transition(&seen(Subject::Window(WindowId(1)))).is_none());
        assert!(!c.own(&table("construct = false")).unwrap().window);
        assert!(c.own(&table("construct = { opacity = 7 }")).is_none());
        assert!(c.own(&table("float = true")).is_none());
    }

    #[test]
    fn lines_start_where_asked() {
        let left = Some(Rect::new(16, 52, 936, 1012));
        assert_eq!(start(Origin::Center, PLATE, left), [1436.0, 558.0]);
        assert_eq!(start(Origin::Corner, PLATE, left), [968.0, 52.0]);
        assert_eq!(start(Origin::Neighbor, PLATE, left), [968.0, 558.0]);
        assert_eq!(start(Origin::Neighbor, PLATE, None), [1436.0, 558.0]);
    }

    #[test]
    fn bad_numbers_are_told() {
        assert!(
            parse(&table("opacity = 2"))
                .unwrap_err()
                .contains("opacity")
        );
        assert!(parse(&table("lines-time = 99999")).is_err());
        assert!(parse(&table("widht = 1")).is_err());
        assert!(parse(&table("curve = { spring = 0.6 }")).is_ok());
    }
}
