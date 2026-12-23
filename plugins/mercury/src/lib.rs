//! «Ртуть»: поверхности появляются жидкими. Панель вытекает из края
//! экрана, меню тянется каплей из своего модуля и отрывается, окно
//! отделяется от соседа, лаунчер растекается из капли. Вид плоский: цвет
//! плашки и тонкая черта, течёт только форма. Закрывается всё тем же путём
//! обратно, быстрее и без капель.
//!
//! Здесь — кто и откуда течёт; само движение — в `flow`, форма — в
//! `shape.glsl`, рисует ядро. Слои и меню берутся, если программа сама
//! назвала свои плашки (Mercurius с `[appear] = "mercury"`), чужие — с
//! `foreign`: иначе программа со своим появлением ожила бы дважды.

mod flow;

use std::collections::HashMap;

use alchemist_api::{
    Color, Core, Effect, Extension, Knob, Opened, Plugin, Rect, Settings, Subject, Transition,
    WindowId, WindowInfo, WorkspaceId,
};
use flow::{Side, Wall};
use mercurius::theme::{Rgba, Theme, ThemeSource};
use serde::{Deserialize, Serialize};

pub static PLUGIN: Plugin =
    Plugin::new("mercury", "«Ртуть»: жидкое появление панелей, меню и окон")
        .with_extension(new)
        .with_rule_keys(&["mercury"])
        .with_knobs(KNOBS, || Settings::of(&Config::default()));

/// Время сцены: мс.
const TIME: (f64, f64, f64) = (100.0, 2000.0, 20.0);

/// Что меняют в приложении настроек.
const KNOBS: &[Knob] = &[
    Knob::toggle(
        "window",
        "Окна",
        "Вытекают из соседа; нет соседа — из капли",
    )
    .group("что течёт"),
    Knob::toggle("panel", "Панель", "Из края экрана").group("что течёт"),
    Knob::toggle("menu", "Меню и карточки", "Из своего модуля или края").group("что течёт"),
    Knob::toggle("center", "Лаунчер", "И другое посреди экрана").group("что течёт"),
    Knob::toggle("foreign", "Чужие программы", "Их слои и меню слоёв").group("что течёт"),
    Knob::number(
        "bounce",
        "Упругость",
        "0 — без проскока",
        (0.0, 1.0, 0.05),
        "",
    )
    .group("форма"),
    Knob::number(
        "neck",
        "Перешеек",
        "Толщина; 0 — без него",
        (0.0, 2.0, 0.1),
        "",
    )
    .group("форма"),
    Knob::toggle("drops", "Капли", "Срываются и тают").group("форма"),
    Knob::number("drop-size", "Размер капель", "", (0.2, 3.0, 0.1), "").group("форма"),
    Knob::number(
        "wobble",
        "Рябь",
        "Дрожь края, пока течёт",
        (0.0, 3.0, 0.1),
        "",
    )
    .group("форма"),
    Knob::number("line", "Черта", "Яркость по краю", (0.0, 1.0, 0.02), "").group("форма"),
    Knob::number("window-time", "Окно", "", TIME, "мс").group("время"),
    Knob::number("panel-time", "Панель", "", TIME, "мс").group("время"),
    Knob::number("menu-time", "Меню и карточки", "", TIME, "мс").group("время"),
    Knob::number("center-time", "Лаунчер", "", TIME, "мс").group("время"),
    Knob::number("close-time", "Закрытие", "Всего", TIME, "мс").group("время"),
    Knob::color("color", "Ртуть", "Пусто — плашка темы").group("цвета"),
    Knob::color("line-color", "Черта", "Пусто — текст темы").group("цвета"),
];

/// Таблица `[mercury]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    window: bool,
    /// Полоса вдоль всего края экрана.
    panel: bool,
    /// Меню, карточки, уведомления, громкость — всё, что у края.
    menu: bool,
    /// То, что посреди экрана: лаунчер.
    center: bool,
    /// И те слои, что не назвали своих плашек.
    foreign: bool,
    bounce: f32,
    neck: f32,
    drops: bool,
    drop_size: f32,
    wobble: f32,
    line: f32,
    window_time: u32,
    panel_time: u32,
    menu_time: u32,
    center_time: u32,
    close_time: u32,
    /// Без своего значения — цвет плашки и текста темы.
    color: Option<Color>,
    line_color: Option<Color>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            // Окна по умолчанию появляются как раньше.
            window: false,
            panel: true,
            menu: true,
            center: true,
            foreign: false,
            bounce: 0.5,
            neck: 1.0,
            drops: true,
            drop_size: 1.0,
            wobble: 1.0,
            line: 0.34,
            window_time: flow::WINDOW as u32,
            panel_time: flow::PANEL as u32,
            menu_time: flow::CARD as u32,
            center_time: flow::DROP as u32,
            close_time: flow::CLOSE as u32,
            color: None,
            line_color: None,
        }
    }
}

fn parse(settings: &Settings) -> Result<Config, String> {
    let config: Config = settings.parse()?;
    for (name, value, max) in [
        ("bounce", config.bounce, 1.0),
        ("neck", config.neck, 4.0),
        ("drop-size", config.drop_size, 5.0),
        ("wobble", config.wobble, 5.0),
        ("line", config.line, 1.0),
    ] {
        if !(0.0..=max).contains(&value) {
            return Err(format!("{name} = {value}: нужно от 0 до {max}"));
        }
    }
    for (name, value) in [
        ("window-time", config.window_time),
        ("panel-time", config.panel_time),
        ("menu-time", config.menu_time),
        ("center-time", config.center_time),
        ("close-time", config.close_time),
    ] {
        if !(50..=10_000).contains(&value) {
            return Err(format!("{name} = {value}: нужно от 50 до 10000 мс"));
        }
    }
    Ok(config)
}

/// Как выглядит: для `flow`.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub bounce: f32,
    pub neck: f32,
    /// Размер капель; 0 — без них.
    pub drops: f32,
    pub wobble: f32,
    pub line: f32,
    pub fill: [f32; 4],
    pub ink: [f32; 4],
}

impl Look {
    /// Затухание пружины: `base` из раскадровки — при упругости посередине.
    pub fn damping(&self, base: f32) -> f32 {
        (base + (0.5 - self.bounce) * 0.8).clamp(0.25, 1.0)
    }
}

fn new(settings: &Settings) -> Result<Box<dyn Extension>, String> {
    let source = ThemeSource::new(None);
    let theme = source.load().unwrap_or_default();
    Ok(Box::new(Mercury {
        config: parse(settings)?,
        table: settings.clone(),
        source,
        theme,
        windows: HashMap::new(),
    }))
}

struct Mercury {
    config: Config,
    /// Таблица, как она в конфиге: поверх неё ложатся правила окон.
    table: Settings,
    source: ThemeSource,
    theme: Theme,
    /// Окна со своим `mercury` в `[[rules]]`.
    windows: HashMap<WindowId, Own>,
}

/// Правило окна: `mercury = false`, `true` или таблица — свои значения
/// ключей `[mercury]`.
enum Own {
    Switch(bool),
    Table(toml::Table),
}

fn own(rules: &Settings) -> Option<Own> {
    match rules.table().get("mercury")? {
        toml::Value::Boolean(on) => Some(Own::Switch(*on)),
        toml::Value::Table(table) => Some(Own::Table(table.clone())),
        _ => None,
    }
}

impl Mercury {
    /// Настройки окна: общие и поверх них — из правила.
    fn window_config(&self, id: WindowId) -> Config {
        let mut config = self.config.clone();
        match self.windows.get(&id) {
            None => {}
            Some(Own::Switch(on)) => config.window = *on,
            Some(Own::Table(own)) => {
                let mut table = self.table.table().clone();
                // Своя таблица без `window` — значит, течёт.
                table.insert("window".into(), true.into());
                table.extend(own.clone());
                // Негодное правило — как у всех.
                if let Ok(own) = parse(&Settings::new(table)) {
                    config = own;
                }
            }
        }
        config
    }

    fn look(&self, config: &Config) -> Look {
        let colors = &self.theme.colors;
        Look {
            bounce: config.bounce,
            neck: config.neck,
            drops: if config.drops { config.drop_size } else { 0.0 },
            wobble: config.wobble,
            line: config.line,
            fill: config.color.map_or(rgba(colors.card), |c| c.0),
            ink: config.line_color.map_or(rgba(colors.text), |c| c.0),
        }
    }
}

fn rgba(color: Rgba) -> [f32; 4] {
    color.0.map(|c| f32::from(c) / 255.0)
}

/// Откуда течёт.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Flow {
    Panel(Wall),
    /// Из стенки, начиная с этой точки вдоль неё.
    Card(Wall, f32),
    Window(Wall),
    Drop,
}

fn middle(side: Side, r: Rect) -> f32 {
    let c = r.center();
    match side {
        Side::Top | Side::Bottom => c.x as f32,
        Side::Left | Side::Right => c.y as f32,
    }
}

fn flow_of(t: &Transition, plate: Rect) -> Flow {
    let monitor = t.monitor;
    match t.subject {
        Subject::Window(_) => t
            .source
            .and_then(|s| Wall::facing(plate, s))
            .map_or(Flow::Drop, Flow::Window),
        Subject::Popup => match t.source.and_then(|s| Some((s, Wall::facing(plate, s)?))) {
            Some((source, wall)) => Flow::Card(wall, middle(wall.side, source)),
            None => Flow::Drop,
        },
        Subject::Layer => {
            let (wall, gap) = Wall::edge(plate, monitor);
            let long = t.rect.w * 10 >= monitor.w * 9 && t.rect.h * 4 <= monitor.h;
            let tall = t.rect.h * 10 >= monitor.h * 9 && t.rect.w * 4 <= monitor.w;
            let across = match wall.side {
                Side::Top | Side::Bottom => monitor.h,
                Side::Left | Side::Right => monitor.w,
            };
            if long || tall {
                Flow::Panel(wall)
            } else if gap * 8 <= across {
                Flow::Card(wall, middle(wall.side, plate))
            } else {
                Flow::Drop
            }
        }
    }
}

impl Extension for Mercury {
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
        if let Some(own) = own(rules) {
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
        let config = match t.subject {
            Subject::Window(id) => self.window_config(id),
            _ if t.declared || self.config.foreign => self.config.clone(),
            _ => return None,
        };
        let plates = flow::few(t.plates.clone());
        let whole = flow::union(&plates);
        let flow = flow_of(t, whole);
        let window = matches!(t.subject, Subject::Window(_));
        let (on, time, scene) = match flow {
            _ if window => (config.window, config.window_time, flow::WINDOW),
            Flow::Panel(_) => (config.panel, config.panel_time, flow::PANEL),
            Flow::Drop => (config.center, config.center_time, flow::DROP),
            _ => (config.menu, config.menu_time, flow::CARD),
        };
        if !on {
            return None;
        }
        // Закрыли, пока было пусто: уводить нечего.
        if t.interrupted
            .is_some_and(|i| i.as_secs_f32() * 2000.0 < time as f32)
        {
            return None;
        }
        // Окно без соседа растекается из капли, но за время окна.
        let scene = if t.opening && flow == Flow::Drop {
            flow::DROP
        } else {
            scene
        };
        let (time, scene) = if t.opening {
            (time, scene)
        } else {
            (config.close_time, flow::CLOSE)
        };
        let at = t.elapsed.as_secs_f32() * 1000.0;
        if at >= time as f32 {
            return None;
        }
        // Дальше — время раскадровки.
        let at = at * scene / time as f32;
        let (monitor, look) = (t.monitor, self.look(&config));
        let mut effect = match (flow, t.opening) {
            (Flow::Panel(wall), true) => flow::panel(at, wall, &plates, monitor, &look),
            (Flow::Panel(wall), false) => flow::panel_away(at, wall, &plates, monitor, &look),
            (Flow::Card(wall, from), true) => flow::card(at, wall, from, &plates, monitor, &look),
            (Flow::Card(wall, from), false) => {
                flow::card_away(at, wall, from, &plates, monitor, &look)
            }
            (Flow::Window(wall), true) => flow::window(at, wall, whole, monitor, &look),
            (Flow::Window(wall), false) => {
                let from = middle(wall.side, whole);
                flow::card_away(at, wall, from, &plates, monitor, &look)
            }
            (Flow::Drop, true) => flow::drop(at, &plates, monitor, &look),
            (Flow::Drop, false) => flow::drop_away(at, &plates, monitor, &look),
        };
        if window {
            flow::as_one(&mut effect);
        }
        Some(effect)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use alchemist_api::Size;

    use super::*;

    fn mercury(table: &str) -> Mercury {
        let table = Settings::new(toml::from_str(table).unwrap());
        Mercury {
            config: parse(&table).unwrap(),
            table,
            source: ThemeSource::new(None),
            theme: Theme::default(),
            windows: HashMap::new(),
        }
    }

    fn seen(subject: Subject, plate: Rect, source: Option<Rect>) -> Transition {
        Transition {
            subject,
            name: "test".into(),
            opening: true,
            rect: plate,
            plates: vec![plate],
            declared: true,
            source,
            monitor: Size::new(1920, 1080),
            interrupted: None,
            elapsed: Duration::ZERO,
        }
    }

    #[test]
    fn everything_flows_from_its_place() {
        let layer = |x, y, w, h| {
            let plate = Rect::new(x, y, w, h);
            flow_of(&seen(Subject::Layer, plate, None), plate)
        };
        assert!(matches!(layer(0, 0, 1920, 42), Flow::Panel(w) if w.side == Side::Top));
        assert!(matches!(layer(1500, 60, 400, 90), Flow::Card(w, _) if w.side == Side::Right));
        assert!(matches!(layer(800, 980, 320, 52), Flow::Card(w, _) if w.side == Side::Bottom));
        assert_eq!(layer(620, 225, 680, 468), Flow::Drop);

        let window = Subject::Window(WindowId(1));
        let plate = Rect::new(968, 52, 936, 1012);
        let left = Rect::new(16, 52, 936, 1012);
        let t = seen(window, plate, Some(left));
        assert!(matches!(flow_of(&t, plate), Flow::Window(w) if w.side == Side::Left));
        assert_eq!(flow_of(&seen(window, plate, None), plate), Flow::Drop);
    }

    #[test]
    fn switches_and_time() {
        let menu = Rect::new(1500, 46, 300, 200);
        let mut t = seen(Subject::Popup, menu, Some(Rect::new(1700, 5, 60, 30)));
        assert!(mercury("").transition(&t).is_some());
        assert!(mercury("menu = false").transition(&t).is_none());
        t.elapsed = Duration::from_millis(500);
        assert!(mercury("").transition(&t).is_some());
        assert!(mercury("menu-time = 400").transition(&t).is_none());
        // Закрывается за своё время.
        t.opening = false;
        assert!(mercury("").transition(&t).is_none());
        // Закрыли в самом начале — просто исчезает, под конец — утекает.
        t.elapsed = Duration::ZERO;
        t.interrupted = Some(Duration::from_millis(100));
        assert!(mercury("").transition(&t).is_none());
        t.interrupted = Some(Duration::from_millis(600));
        assert!(mercury("").transition(&t).is_some());
        // Программа не назвала плашек — только с `foreign`.
        t = Transition {
            declared: false,
            elapsed: Duration::ZERO,
            ..t
        };
        assert!(mercury("").transition(&t).is_none());
        assert!(mercury("foreign = true").transition(&t).is_some());
    }

    #[test]
    fn one_window_has_its_own_mercury() {
        let id = WindowId(7);
        let t = seen(Subject::Window(id), Rect::new(100, 100, 800, 600), None);
        let mut m = mercury("bounce = 0.2");
        assert!(m.transition(&t).is_none(), "окна по умолчанию — как раньше");
        let rule = |text: &str| own(&Settings::new(toml::from_str(text).unwrap())).unwrap();
        m.windows.insert(id, rule("mercury = true"));
        assert!(m.transition(&t).is_some());
        m.windows
            .insert(id, rule("mercury = { window-time = 900, drops = false }"));
        let config = m.window_config(id);
        assert_eq!((config.window_time, config.drops), (900, false));
        assert_eq!(config.bounce, 0.2, "остальное — из [mercury]");
        assert!(config.window);
        m.windows.insert(id, rule("mercury = { bounce = 7 }"));
        assert!(!m.window_config(id).window, "негодное правило — как у всех");
    }

    #[test]
    fn bad_numbers_are_told() {
        let check = |text: &str| parse(&Settings::new(toml::from_str(text).unwrap()));
        assert!(check("bounce = 1.5").unwrap_err().contains("bounce"));
        assert!(check("menu-time = 0").unwrap_err().contains("menu-time"));
        assert!(check("nek = 1").is_err());
    }
}
