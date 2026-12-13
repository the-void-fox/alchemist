//! Правила окон: `[[rules]]` в конфиге. Окно сверяется с правилами один
//! раз — когда появляется; подошедшие применяются по порядку, и
//! последующее правило перекрывает предыдущее.

use alchemist_api::WindowInfo;
use anyhow::{Context, Result, bail};
use regex_automata::meta::Regex;
use serde::Deserialize;

use crate::workspace::Cover;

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
}

/// Что правила решили о новом окне. `None` — правила молчат.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decision {
    /// Номер стола с нуля.
    pub workspace: Option<usize>,
    pub monitor: Option<String>,
    pub floating: Option<bool>,
    pub cover: Option<Option<Cover>>,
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
    }
}
