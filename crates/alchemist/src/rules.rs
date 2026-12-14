//! Правила окон: `[[rules]]` в конфиге. Окно сверяется с правилами один
//! раз — когда появляется; подошедшие применяются по порядку, и
//! последующее правило перекрывает предыдущее.

use alchemist_api::WindowInfo;
use anyhow::{Context, Result, bail};
use regex_automata::meta::Regex;
use serde::Deserialize;

use crate::{
    animation::{self, Layers, WINDOW_KINDS},
    place::Fields,
    workspace::Cover,
};

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct RuleConfig {
    /// Регулярное выражение для app_id (у X11 — класс окна). Ищется в любом
    /// месте строки: точное совпадение — `^steam$`.
    pub app_id: Option<String>,
    /// Регулярное выражение для заголовка.
    pub title: Option<String>,
    /// Стол (с 1) на мониторе `monitor` или на мониторе в фокусе. Окно
    /// открывается там, а показывать стол или нет — не трогаем.
    pub workspace: Option<usize>,
    pub monitor: Option<String>,
    pub floating: Option<bool>,
    pub fullscreen: Option<bool>,
    pub maximized: Option<bool>,
    /// На всех столах своего монитора (картинка в картинке). Окно при этом
    /// плавает.
    pub pin: Option<bool>,
    /// Открыть на спецстоле с этим именем (спецстол не показывается).
    pub special: Option<String>,
    /// Место плавающего окна: отступ от края свободной части монитора
    /// (left или right, top или bottom; нет — посередине) и размер.
    pub left: Option<i32>,
    pub right: Option<i32>,
    pub top: Option<i32>,
    pub bottom: Option<i32>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    /// Помнить ли, куда окно передвинули (memory.rs). Запомненное главнее
    /// места из правила; `false` — окно всегда открывается по правилу.
    pub remember: Option<bool>,
    /// Свои анимации окна: слои `default`, `move`, `open`, `close` поверх
    /// `[animations]`.
    pub animations: Option<Layers>,
}

impl RuleConfig {
    fn fields(&self) -> Fields {
        Fields {
            left: self.left,
            right: self.right,
            top: self.top,
            bottom: self.bottom,
            width: self.width,
            height: self.height,
        }
    }
}

/// Что правила решили о новом окне. `None` — правила молчат.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Decision {
    /// Номер стола с нуля.
    pub workspace: Option<usize>,
    pub monitor: Option<String>,
    pub floating: Option<bool>,
    pub cover: Option<Option<Cover>>,
    pub pin: Option<bool>,
    pub special: Option<String>,
    /// Место, если окно плавает.
    pub fields: Fields,
    pub remember: Option<bool>,
    /// Слои анимаций окна, сложенные из всех подошедших правил.
    pub animations: Layers,
}

struct Rule {
    app_id: Option<Regex>,
    title: Option<Regex>,
    config: RuleConfig,
}

#[derive(Default)]
pub struct Rules(Vec<Rule>);

impl Rules {
    pub fn compile(configs: &[RuleConfig]) -> Result<Self> {
        let mut rules = Vec::new();
        for (i, config) in configs.iter().enumerate() {
            let context = || format!("правило {} в [[rules]]", i + 1);
            if config.app_id.is_none() && config.title.is_none() {
                bail!("{}: нужен app-id или title", context());
            }
            if config.workspace == Some(0) {
                bail!("{}: столы считаются с 1", context());
            }
            if config.fullscreen == Some(true) && config.maximized == Some(true) {
                bail!("{}: fullscreen и maximized сразу", context());
            }
            if let Err(e) = config.fields().check() {
                bail!("{}: {e}", context());
            }
            if let Some(layers) = &config.animations
                && let Err(e) = animation::check_layers(layers, &WINDOW_KINDS, "animations")
            {
                bail!("{}: {e}", context());
            }
            let compile = |pattern: &Option<String>| {
                pattern
                    .as_deref()
                    .map(Regex::new)
                    .transpose()
                    .with_context(context)
            };
            rules.push(Rule {
                app_id: compile(&config.app_id)?,
                title: compile(&config.title)?,
                config: config.clone(),
            });
        }
        Ok(Self(rules))
    }

    pub fn decide(&self, info: &WindowInfo) -> Decision {
        let mut decision = Decision::default();
        let matches = |regex: &Option<Regex>, text: &Option<String>| match regex {
            None => true,
            Some(regex) => text.as_deref().is_some_and(|t| regex.is_match(t)),
        };
        for rule in &self.0 {
            if !matches(&rule.app_id, &info.app_id) || !matches(&rule.title, &info.title) {
                continue;
            }
            let c = &rule.config;
            if let Some(n) = c.workspace {
                decision.workspace = Some(n - 1);
            }
            if let Some(monitor) = &c.monitor {
                decision.monitor = Some(monitor.clone());
            }
            if let Some(floating) = c.floating {
                decision.floating = Some(floating);
            }
            if let Some(pin) = c.pin {
                decision.pin = Some(pin);
            }
            if let Some(special) = &c.special {
                decision.special = Some(special.clone());
            }
            decision.fields.merge(&c.fields());
            if let Some(remember) = c.remember {
                decision.remember = Some(remember);
            }
            for (name, layer) in c.animations.iter().flatten() {
                decision
                    .animations
                    .entry(name.clone())
                    .or_default()
                    .merge(layer);
            }
            match (c.fullscreen, c.maximized) {
                (Some(true), _) => decision.cover = Some(Some(Cover::Fullscreen)),
                (_, Some(true)) => decision.cover = Some(Some(Cover::Maximized)),
                (Some(false), _) | (_, Some(false)) => decision.cover = Some(None),
                _ => {}
            }
        }
        decision
    }
}

#[cfg(test)]
mod tests {
    use alchemist_api::WindowId;

    use super::*;

    fn window(app_id: &str, title: &str) -> WindowInfo {
        WindowInfo {
            id: WindowId(1),
            app_id: Some(app_id.into()),
            title: Some(title.into()),
        }
    }

    fn rules(toml: &str) -> Result<Rules> {
        #[derive(Deserialize)]
        struct File {
            rules: Vec<RuleConfig>,
        }
        let file: File = toml::from_str(toml)?;
        Rules::compile(&file.rules)
    }

    #[test]
    fn later_rules_override_and_unmatched_stay_silent() {
        let rules = rules(
            r#"
            [[rules]]
            app-id = "^steam$"
            workspace = 5
            floating = true

            [[rules]]
            app-id = "^steam$"
            title = "Friends"
            floating = false
            fullscreen = true

            [[rules]]
            title = "Picture-in-Picture"
            floating = true
            monitor = "HDMI-A-1"
            right = 16
            bottom = 16

            [[rules]]
            title = "Picture-in-Picture"
            left = 0
            width = 480
            remember = false
            animations.default.duration = 100
            animations.open.enabled = false

            [[rules]]
            title = "Picture"
            animations.default.curve = "linear"
            "#,
        )
        .unwrap();
        let main = rules.decide(&window("steam", "Steam"));
        assert_eq!(main.workspace, Some(4));
        assert_eq!(main.floating, Some(true));
        assert_eq!(main.cover, None);

        let friends = rules.decide(&window("steam", "Friends List"));
        assert_eq!(friends.floating, Some(false));
        assert_eq!(friends.cover, Some(Some(Cover::Fullscreen)));

        let pip = rules.decide(&window("firefox", "Picture-in-Picture"));
        assert_eq!(pip.monitor.as_deref(), Some("HDMI-A-1"));
        // Место складывается из правил; left отменяет right.
        let place = pip.fields;
        assert_eq!(
            (place.left, place.right, place.bottom),
            (Some(0), None, Some(16))
        );
        assert_eq!(place.width, Some(480));
        assert_eq!(pip.remember, Some(false));
        // Слои анимаций складываются: длительность из одного правила, кривая
        // из другого.
        let default = &pip.animations["default"];
        assert_eq!(default.duration, Some(100));
        assert!(default.curve.is_some());
        assert_eq!(pip.animations["open"].enabled, Some(false));
        assert_eq!(
            rules.decide(&window("steamwebhelper", "x")),
            Decision::default()
        );
    }

    #[test]
    fn bad_rules_are_errors() {
        assert!(rules("[[rules]]\nfloating = true").is_err());
        assert!(rules("[[rules]]\napp-id = \"(\"").is_err());
        assert!(rules("[[rules]]\napp-id = \"a\"\nworkspace = 0").is_err());
        assert!(rules("[[rules]]\napp-id = \"a\"\nfullscreen = true\nmaximized = true").is_err());
        assert!(rules("[[rules]]\napp-id = \"a\"\nsize = 3").is_err());
        assert!(rules("[[rules]]\napp-id = \"a\"\nleft = 1\nright = 1").is_err());
        assert!(rules("[[rules]]\napp-id = \"a\"\nheight = -5").is_err());
        // Смена стола — не у окна.
        assert!(rules("[[rules]]\napp-id = \"a\"\nanimations.workspace.enabled = false").is_err());
        assert!(rules("[[rules]]\napp-id = \"a\"\nanimations.open.slowdown = 0").is_err());
    }
}
