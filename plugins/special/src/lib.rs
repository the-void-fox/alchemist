//! Спецстолы: столы с именем («music», «notes») поверх открытого стола
//! монитора, как special workspace в Hyprland и scratchpad в mango.
//!
//! Действия: `special [ИМЯ [КОМАНДА]]` — показать спецстол на мониторе в
//! фокусе или спрятать; пустой — запустить КОМАНДУ, её окно откроется на нём
//! (без имени — `scratch`). `move-to-special [ИМЯ]` — окно в фокусе туда, не
//! показывая; окно со спецстола — обратно. `move-from-special` — окно со
//! спецстола на открытый стол. Ключ правил: `special = "ИМЯ"` — открыть окно
//! сразу там.
//!
//! Спрятать спецстол можно ещё щелчком по пустому месту (по затемнённому
//! столу под ним или по самому спецстолу, где нет окон) и клавишей Esc —
//! когда именно, решает `escape`.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use alchemist_api::{
    Core, Extension, Key, Knob, Opened, Overlay, Plugin, Point, Settings, WindowId, WindowInfo,
    WorkspaceId,
};
use serde::{Deserialize, Serialize};

pub static PLUGIN: Plugin = Plugin::new("special", "Спецстолы поверх открытого стола")
    .with_extension(new)
    .with_actions(&["special", "move-to-special", "move-from-special"])
    .with_rule_keys(&["special"])
    .with_knobs(KNOBS, || Settings::of(&Config::default()));

/// Что меняют в приложении настроек.
const KNOBS: &[Knob] = &[
    Knob::text(
        "layout",
        "Макет",
        "Имя макета спецстолов; применить — Enter",
    ),
    Knob::number(
        "margin",
        "Отступ",
        "Вокруг виден стол под ним",
        (0.0, 200.0, 4.0),
        "px",
    ),
    Knob::number(
        "dim",
        "Затемнение",
        "Стол под спецстолом",
        (0.0, 1.0, 0.05),
        "",
    ),
    Knob::toggle("hide-on-switch", "Прятать при смене стола", ""),
    Knob::toggle(
        "hide-when-empty",
        "Прятать пустой",
        "Когда ушло последнее окно",
    ),
    Knob::choice(
        "escape",
        "Esc прячет",
        "Двойной: первый Esc получает окно",
        &[
            ("нет", "never"),
            ("пустой", "empty"),
            ("двойной", "double"),
            ("всегда", "always"),
        ],
    )
    .group("клавиша Esc"),
    Knob::number(
        "double-escape",
        "Ждать второй",
        "Для двойного Esc",
        (100.0, 1000.0, 50.0),
        "мс",
    )
    .group("клавиша Esc"),
];

/// Имя спецстола, если в действии его не назвали.
pub const SCRATCH: &str = "scratch";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    /// Макет спецстолов; нет такого — макет по умолчанию.
    layout: Option<String>,
    /// Отступ от краёв: вокруг виден затемнённый стол.
    margin: i32,
    /// Затемнение стола под спецстолом, от 0 до 1.
    dim: f32,
    /// Сменили стол — спецстол прячется.
    hide_on_switch: bool,
    /// Ушло последнее окно — спецстол прячется.
    hide_when_empty: bool,
    /// Когда Esc прячет спецстол.
    escape: Escape,
    /// Для `escape = "double"`: сколько ждать второго нажатия, мс.
    double_escape: u64,
}

/// Узнать, нужна ли программе клавиша, нельзя: Wayland отдаёт клавишу окну
/// и ответа не ждёт. Поэтому выбирает пользователь.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
enum Escape {
    /// Никогда: Esc всегда получает окно.
    Never,
    /// Только когда на спецстоле нет окна в фокусе — пустой спецстол.
    /// Окну Esc не нужен, раз окна нет.
    #[default]
    Empty,
    /// Двойной Esc: первый получает окно, второй, нажатый быстро, прячет.
    Double,
    /// Всегда: окна на спецстоле Esc не получают.
    Always,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            layout: Some("tiling".into()),
            margin: 48,
            dim: 0.4,
            hide_on_switch: true,
            hide_when_empty: true,
            escape: Escape::Empty,
            double_escape: 400,
        }
    }
}

fn parse(settings: &Settings) -> Result<Config, String> {
    let config: Config = settings.parse()?;
    if !(0.0..=1.0).contains(&config.dim) {
        return Err(format!("dim = {}: нужно от 0 до 1", config.dim));
    }
    if config.margin < 0 {
        return Err(format!("margin = {}: нужно 0 или больше", config.margin));
    }
    Ok(config)
}

fn new(settings: &Settings) -> Result<Box<dyn Extension>, String> {
    Ok(Box::new(Special {
        config: parse(settings)?,
        names: BTreeMap::new(),
        escaped: None,
    }))
}

/// Ключи правил, которые читает плагин.
#[derive(Deserialize)]
struct RuleKeys {
    special: Option<String>,
}

struct Special {
    config: Config,
    /// Спецстолы по имени; заводятся, когда их впервые позвали.
    names: BTreeMap<String, WorkspaceId>,
    /// Когда Esc на спецстоле получило окно (`escape = "double"`).
    escaped: Option<Instant>,
}

impl Special {
    fn ours(&self, ws: WorkspaceId) -> bool {
        self.names.values().any(|&s| s == ws)
    }

    fn workspace(&mut self, name: &str, core: &mut dyn Core) -> WorkspaceId {
        if let Some(&ws) = self.names.get(name) {
            return ws;
        }
        let ws = core.new_workspace(name, self.config.layout.as_deref());
        self.names.insert(name.to_owned(), ws);
        ws
    }

    fn overlay(&self, ws: WorkspaceId) -> Overlay {
        Overlay {
            workspace: ws,
            margin: self.config.margin,
            dim: self.config.dim,
        }
    }

    /// Спецстол, который показан на мониторе в фокусе.
    fn shown(&self, core: &dyn Core) -> Option<(String, WorkspaceId)> {
        let monitor = core.focused_monitor()?;
        let ws = core.overlay(&monitor).filter(|&ws| self.ours(ws))?;
        Some((monitor, ws))
    }

    fn toggle(&mut self, name: &str, command: Option<&str>, core: &mut dyn Core) {
        let Some(monitor) = core.focused_monitor() else {
            return;
        };
        let ws = self.workspace(name, core);
        if core.overlay(&monitor) == Some(ws) {
            core.hide_overlay(&monitor);
            return;
        }
        core.show_overlay(&monitor, self.overlay(ws));
        if let Some(command) = command
            && core.windows(ws).is_empty()
        {
            core.spawn(command);
        }
    }

    /// Окно в фокусе — на спецстол `name`, а с него — на открытый стол.
    fn move_to(&mut self, name: &str, core: &mut dyn Core) {
        let Some(id) = core.focused_window() else {
            return;
        };
        let ws = self.workspace(name, core);
        let from = core.workspace_of(id);
        if from == Some(ws) {
            self.move_out(id, ws, core);
        } else {
            core.move_window(id, ws);
            if let Some(from) = from {
                self.hide_if_empty(from, core);
            }
        }
    }

    /// Окно `id` со спецстола `ws` — на открытый стол монитора, где спецстол
    /// показан (или монитора в фокусе).
    fn move_out(&mut self, id: WindowId, ws: WorkspaceId, core: &mut dyn Core) {
        let Some(monitor) = core.overlay_monitor(ws).or_else(|| core.focused_monitor()) else {
            return;
        };
        let Some(target) = core.shown_workspace(&monitor) else {
            return;
        };
        core.move_window(id, target);
        self.hide_if_empty(ws, core);
    }

    fn hide_if_empty(&self, ws: WorkspaceId, core: &mut dyn Core) {
        if self.config.hide_when_empty
            && self.ours(ws)
            && core.windows(ws).is_empty()
            && let Some(monitor) = core.overlay_monitor(ws)
        {
            core.hide_overlay(&monitor);
        }
    }
}

impl Extension for Special {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        self.config = parse(settings)?;
        Ok(())
    }

    fn action(&mut self, name: &str, args: &str, core: &mut dyn Core) {
        let args = args.trim();
        // Первое слово — имя спецстола, остальное — команда целиком.
        let (special, rest) = match args.split_once(char::is_whitespace) {
            Some((special, rest)) => (special, Some(rest.trim()).filter(|r| !r.is_empty())),
            None if args.is_empty() => (SCRATCH, None),
            None => (args, None),
        };
        match name {
            "special" => self.toggle(special, rest, core),
            "move-to-special" => self.move_to(special, core),
            "move-from-special" => {
                if let Some(id) = core.focused_window()
                    && let Some(ws) = core.workspace_of(id).filter(|&ws| self.ours(ws))
                {
                    self.move_out(id, ws, core);
                }
            }
            _ => {}
        }
    }

    fn window_opened(&mut self, _: &WindowInfo, rules: &Settings, core: &mut dyn Core) -> Opened {
        let Ok(RuleKeys {
            special: Some(name),
        }) = rules.parse()
        else {
            return Opened::default();
        };
        let ws = self.workspace(&name, core);
        Opened {
            workspace: Some(ws),
            ..Opened::default()
        }
    }

    fn window_left(&mut self, _: WindowId, from: WorkspaceId, _gone: bool, core: &mut dyn Core) {
        self.hide_if_empty(from, core);
    }

    fn workspace_switching(
        &mut self,
        monitor: &str,
        _: WorkspaceId,
        _: WorkspaceId,
        core: &mut dyn Core,
    ) {
        if self.config.hide_on_switch && core.overlay(monitor).is_some_and(|ws| self.ours(ws)) {
            core.hide_overlay(monitor);
        }
    }

    fn key(&mut self, key: &Key, core: &dyn Core) -> bool {
        if key.name != "Escape" || key.modifiers {
            return false;
        }
        let Some((_, ws)) = self.shown(core) else {
            return false;
        };
        match self.config.escape {
            Escape::Never => false,
            Escape::Always => true,
            Escape::Empty => core
                .focused_window()
                .is_none_or(|id| core.workspace_of(id) != Some(ws)),
            Escape::Double => {
                let window = Duration::from_millis(self.config.double_escape);
                let now = Instant::now();
                if self
                    .escaped
                    .is_some_and(|at| now.duration_since(at) <= window)
                {
                    self.escaped = None;
                    true
                } else {
                    self.escaped = Some(now);
                    false
                }
            }
        }
    }

    fn key_taken(&mut self, _: &Key, core: &mut dyn Core) {
        if let Some((monitor, _)) = self.shown(core) {
            core.hide_overlay(&monitor);
        }
    }

    fn click(&mut self, monitor: &str, _at: Point, core: &mut dyn Core) -> bool {
        if core.overlay(monitor).is_some_and(|ws| self.ours(ws)) {
            core.hide_overlay(monitor);
            return true;
        }
        false
    }

    fn reveal(&mut self, ws: WorkspaceId, core: &mut dyn Core) -> bool {
        if !self.ours(ws) {
            return false;
        }
        let Some(monitor) = core.focused_monitor() else {
            return false;
        };
        core.show_overlay(&monitor, self.overlay(ws));
        true
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// Ядро понарошку: один монитор «M», открытый стол 0.
    #[derive(Default)]
    struct Fake {
        next: usize,
        windows: HashMap<usize, Vec<WindowId>>,
        overlay: Option<WorkspaceId>,
        focused: Option<WindowId>,
        spawned: Vec<String>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                next: 1,
                ..Self::default()
            }
        }
    }

    impl Core for Fake {
        fn focused_monitor(&self) -> Option<String> {
            Some("M".into())
        }
        fn focused_window(&self) -> Option<WindowId> {
            self.focused
        }
        fn shown_workspace(&self, _: &str) -> Option<WorkspaceId> {
            Some(WorkspaceId(0))
        }
        fn overlay(&self, _: &str) -> Option<WorkspaceId> {
            self.overlay
        }
        fn overlay_monitor(&self, ws: WorkspaceId) -> Option<String> {
            (self.overlay == Some(ws)).then(|| "M".into())
        }
        fn windows(&self, ws: WorkspaceId) -> Vec<WindowId> {
            self.windows.get(&ws.0).cloned().unwrap_or_default()
        }
        fn workspace_of(&self, id: WindowId) -> Option<WorkspaceId> {
            self.windows
                .iter()
                .find(|(_, w)| w.contains(&id))
                .map(|(&ws, _)| WorkspaceId(ws))
        }
        fn is_floating(&self, _: WindowId) -> bool {
            false
        }
        fn new_workspace(&mut self, _: &str, _: Option<&str>) -> WorkspaceId {
            self.next += 1;
            WorkspaceId(self.next - 1)
        }
        fn show_overlay(&mut self, _: &str, overlay: Overlay) {
            self.overlay = Some(overlay.workspace);
        }
        fn hide_overlay(&mut self, _: &str) {
            self.overlay = None;
        }
        fn move_window(&mut self, id: WindowId, to: WorkspaceId) {
            for list in self.windows.values_mut() {
                list.retain(|&w| w != id);
            }
            self.windows.entry(to.0).or_default().push(id);
        }
        fn set_floating(&mut self, _: WindowId, _: bool) {}
        fn mark(&mut self, _: WindowId, _: &str, _: bool) {}
        fn spawn(&mut self, command: &str) {
            self.spawned.push(command.into());
        }

        fn timer(&mut self, _: std::time::Duration, _: u64) {}
        fn idle_for(&self) -> std::time::Duration {
            std::time::Duration::ZERO
        }
        fn idle_inhibited(&self) -> bool {
            false
        }
        fn is_locked(&self) -> bool {
            false
        }
        fn screen_off(&mut self) {}
    }

    fn special(toml: &str) -> Box<dyn Extension> {
        new(&Settings::new(toml::from_str(toml).unwrap())).unwrap()
    }

    const ESC: Key = Key {
        name: "Escape",
        modifiers: false,
    };

    #[test]
    fn toggles_and_spawns_into_an_empty_one() {
        let (mut s, mut core) = (special(""), Fake::new());
        s.action("special", "music  amberol --new", &mut core);
        assert_eq!(core.overlay, Some(WorkspaceId(1)));
        assert_eq!(core.spawned, ["amberol --new"]);
        // Окно появилось — повторный вызов только прячет.
        core.windows.insert(1, vec![WindowId(7)]);
        s.action("special", "music  amberol --new", &mut core);
        assert_eq!(core.overlay, None);
        s.action("special", "music amberol --new", &mut core);
        assert_eq!(core.overlay, Some(WorkspaceId(1)));
        assert_eq!(core.spawned.len(), 1);
        // Без имени — scratch, свой стол.
        s.action("special", "", &mut core);
        assert_eq!(core.overlay, Some(WorkspaceId(2)));
    }

    #[test]
    fn moves_in_and_out_and_hides_when_empty() {
        let (mut s, mut core) = (special(""), Fake::new());
        core.windows.insert(0, vec![WindowId(1)]);
        core.focused = Some(WindowId(1));
        s.action("move-to-special", "", &mut core);
        assert_eq!(core.workspace_of(WindowId(1)), Some(WorkspaceId(1)));
        assert_eq!(core.overlay, None, "перенос спецстол не показывает");
        s.action("special", "", &mut core);
        s.action("move-from-special", "", &mut core);
        assert_eq!(core.workspace_of(WindowId(1)), Some(WorkspaceId(0)));
        assert_eq!(core.overlay, None, "опустел — спрятан");
    }

    #[test]
    fn click_on_empty_space_hides() {
        let (mut s, mut core) = (special(""), Fake::new());
        assert!(!s.click("M", Point::new(0, 0), &mut core));
        s.action("special", "", &mut core);
        assert!(s.click("M", Point::new(500, 500), &mut core));
        assert_eq!(core.overlay, None);
    }

    #[test]
    fn escape_modes() {
        // empty: окно спецстола в фокусе — Esc его.
        let (mut s, mut core) = (special(""), Fake::new());
        s.action("special", "", &mut core);
        assert!(s.key(&ESC, &core), "пустой — Esc прячет");
        core.windows.insert(1, vec![WindowId(3)]);
        core.focused = Some(WindowId(3));
        assert!(!s.key(&ESC, &core), "окно в фокусе — Esc ему");
        assert!(
            !s.key(
                &Key {
                    name: "Escape",
                    modifiers: true
                },
                &core
            ),
            "с модификатором — не наш"
        );
        // double: второй быстрый Esc.
        let mut s = special("escape = \"double\"");
        s.action("special", "", &mut core);
        assert!(!s.key(&ESC, &core));
        assert!(s.key(&ESC, &core));
        s.key_taken(&ESC, &mut core);
        assert_eq!(core.overlay, None);
        // never и always.
        let mut s = special("escape = \"never\"");
        s.action("special", "", &mut core);
        assert!(!s.key(&ESC, &core));
        let mut s = special("escape = \"always\"");
        s.action("special", "", &mut core);
        assert!(s.key(&ESC, &core));
        // Спецстол не показан — Esc не наш.
        core.overlay = None;
        assert!(!s.key(&ESC, &core));
    }

    #[test]
    fn rule_puts_window_on_a_hidden_special() {
        let (mut s, mut core) = (special(""), Fake::new());
        let rules = Settings::new(toml::from_str("special = \"notes\"\npin = true").unwrap());
        let opened = s.window_opened(&WindowInfo::new(WindowId(5)), &rules, &mut core);
        assert_eq!(opened.workspace, Some(WorkspaceId(1)));
        assert_eq!(core.overlay, None);
        assert!(s.reveal(WorkspaceId(1), &mut core));
        assert_eq!(core.overlay, Some(WorkspaceId(1)));
    }

    #[test]
    fn switching_hides_unless_told_otherwise() {
        let (mut s, mut core) = (special(""), Fake::new());
        s.action("special", "", &mut core);
        s.workspace_switching("M", WorkspaceId(0), WorkspaceId(9), &mut core);
        assert_eq!(core.overlay, None);
        s.configure(&Settings::new(
            toml::from_str("hide-on-switch = false").unwrap(),
        ))
        .unwrap();
        s.action("special", "", &mut core);
        s.workspace_switching("M", WorkspaceId(0), WorkspaceId(9), &mut core);
        assert!(core.overlay.is_some());
        assert!(
            s.configure(&Settings::new(toml::from_str("dim = 2.0").unwrap()))
                .is_err()
        );
    }
}
