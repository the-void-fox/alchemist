//! Плагины: какие собраны, какие включены в конфиге, их настройки.

use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};

use alchemist_api::{Extension, Layout, Plugin, Settings};
use anyhow::{Context, Result, anyhow, bail};
use tracing::warn;

use crate::{
    config::{Config, LayoutConfig},
    state::WORKSPACES,
};

/// Плагины, вошедшие в сборку. Какие — решают cargo-фичи с их именами.
// По push на плагин: у каждого свой #[cfg], в vec![] так не записать.
#[allow(unused_mut, clippy::vec_init_then_push)]
pub fn built() -> Vec<&'static Plugin> {
    let mut list: Vec<&'static Plugin> = Vec::new();
    #[cfg(feature = "floating")]
    list.push(&alchemist_floating::PLUGIN);
    #[cfg(feature = "scrolling")]
    list.push(&alchemist_scrolling::PLUGIN);
    #[cfg(feature = "tiling")]
    list.push(&alchemist_tiling::PLUGIN);
    #[cfg(feature = "special")]
    list.push(&alchemist_special::PLUGIN);
    #[cfg(feature = "pin")]
    list.push(&alchemist_pin::PLUGIN);
    #[cfg(feature = "memory")]
    list.push(&alchemist_memory::PLUGIN);
    #[cfg(feature = "idle")]
    list.push(&alchemist_idle::PLUGIN);
    #[cfg(feature = "ask")]
    list.push(&alchemist_ask::PLUGIN);
    #[cfg(feature = "overview")]
    list.push(&alchemist_overview::PLUGIN);
    #[cfg(feature = "switcher")]
    list.push(&alchemist_switcher::PLUGIN);
    #[cfg(feature = "frames")]
    list.push(&alchemist_frames::PLUGIN);
    // Раньше «ртути»: у кого включены обе, строится.
    #[cfg(feature = "construct")]
    list.push(&alchemist_construct::PLUGIN);
    #[cfg(feature = "mercury")]
    list.push(&alchemist_mercury::PLUGIN);
    list
}

/// Имена плагинов, не вошедших в сборку: интерфейс покажет, что такие
/// бывают и как их собрать.
#[allow(unused_mut, clippy::vec_init_then_push)]
#[cfg(feature = "ipc")]
pub fn missing() -> Vec<&'static str> {
    let mut list: Vec<&'static str> = Vec::new();
    #[cfg(not(feature = "floating"))]
    list.push("floating");
    #[cfg(not(feature = "scrolling"))]
    list.push("scrolling");
    #[cfg(not(feature = "tiling"))]
    list.push("tiling");
    #[cfg(not(feature = "special"))]
    list.push("special");
    #[cfg(not(feature = "pin"))]
    list.push("pin");
    #[cfg(not(feature = "memory"))]
    list.push("memory");
    #[cfg(not(feature = "idle"))]
    list.push("idle");
    #[cfg(not(feature = "ask"))]
    list.push("ask");
    #[cfg(not(feature = "overview"))]
    list.push("overview");
    #[cfg(not(feature = "switcher"))]
    list.push("switcher");
    #[cfg(not(feature = "frames"))]
    list.push("frames");
    #[cfg(not(feature = "construct"))]
    list.push("construct");
    #[cfg(not(feature = "mercury"))]
    list.push("mercury");
    list
}

/// Подкоманда `alchemist <name>` какого-нибудь собранного плагина.
pub fn cli(name: &str) -> Option<&'static alchemist_api::Cli> {
    built()
        .into_iter()
        .flat_map(|p| p.cli())
        .find(|c| c.name == name)
}

/// Строки подкоманд плагинов для --help.
pub fn cli_help() -> String {
    let mut out = String::new();
    for c in built().into_iter().flat_map(|p| p.cli()) {
        let left = format!("  alchemist {}", c.name);
        out.push_str(&format!("{left:<44}{}\n", c.about));
    }
    out
}

/// Ключи `[[rules]]` всех собранных дополнений: включены они или нет, ключ
/// не опечатка.
pub fn rule_keys() -> Vec<&'static str> {
    built()
        .iter()
        .flat_map(|p| p.rule_keys())
        .copied()
        .collect()
}

/// Дополнение, созданное из плагина.
pub struct Loaded {
    pub plugin: &'static str,
    pub extension: Box<dyn Extension>,
    /// Номер создания: таймер выключенного и снова включённого плагина не
    /// попадёт в новое дополнение.
    pub generation: u64,
}

/// Какие плагины выключили и какие включили, в порядке списков.
pub fn diff<'a>(old: &[&'a str], new: &[&'a str]) -> (Vec<&'a str>, Vec<&'a str>) {
    let removed = old.iter().filter(|p| !new.contains(p)).copied().collect();
    let added = new.iter().filter(|p| !old.contains(p)).copied().collect();
    (removed, added)
}

/// Таблицы ядра в конфиге: плагину так называться нельзя.
const RESERVED: &[&str] = &[
    "plugins",
    "decorations",
    "layout",
    "input",
    "outputs",
    "animations",
    "xwayland",
    "rules",
    "autostart",
    "ipc",
    "binds",
    "permissions",
    "workspaces",
    "render",
    "modes",
    "config",
    "session",
];

/// Макеты из таблицы [layout], сверенные с загруженными плагинами.
pub struct Layouts {
    /// `[layout] default`, сверенный с загруженными макетами.
    pub default: String,
    /// Порядок для layout-next.
    pub cycle: Vec<String>,
    /// Макет каждого стола, с нуля.
    pub workspaces: Vec<String>,
}

pub struct Registry {
    plugins: Vec<&'static Plugin>,
    settings: HashMap<&'static str, Settings>,
}

impl Registry {
    pub fn load(config: &Config) -> Result<Self> {
        let built = built();
        let names =
            |list: &[&'static Plugin]| list.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ");

        let plugins: Vec<&'static Plugin> = match &config.plugins {
            None => built.clone(),
            Some(wanted) => wanted
                .iter()
                .map(|name| {
                    built
                        .iter()
                        .copied()
                        .find(|p| p.name() == name)
                        .ok_or_else(|| {
                            anyhow!("плагин «{name}» не собран; в сборке: {}", names(&built))
                        })
                })
                .collect::<Result<_>>()?,
        };

        if let Some(p) = plugins.iter().find(|p| RESERVED.contains(&p.name())) {
            bail!(
                "плагин не может называться «{}»: так называется таблица ядра",
                p.name()
            );
        }
        for key in config.plugin_settings.keys() {
            if !built.iter().any(|p| p.name() == key) {
                warn!("в конфиге таблица [{key}], но плагина «{key}» в сборке нет");
            }
        }

        let mut settings = HashMap::new();
        for p in &plugins {
            let table = match config.plugin_settings.get(p.name()) {
                None => toml::Table::new(),
                Some(toml::Value::Table(table)) => table.clone(),
                Some(_) => bail!("[{}] в конфиге должна быть таблицей", p.name()),
            };
            settings.insert(p.name(), Settings::new(table));
        }

        // Действие дополнения не может зваться как действие ядра или другого
        // дополнения: до него не дойдёт.
        let mut owners: HashMap<&str, &str> = HashMap::new();
        for p in &plugins {
            for &action in p.actions() {
                if crate::binds::is_core_action(action) {
                    bail!("плагин «{}»: действие «{action}» уже есть у ядра", p.name());
                }
                if let Some(other) = owners.insert(action, p.name()) {
                    bail!(
                        "действие «{action}» есть у плагинов «{other}» и «{}»",
                        p.name()
                    );
                }
            }
        }

        let registry = Self { plugins, settings };
        // Настройки проверяем сразу: ошибка видна при запуске, а не при
        // первом переключении на этот макет.
        registry.new_extensions()?;
        let layouts = registry.layouts();
        if layouts.is_empty() {
            bail!("ни один включённый плагин не даёт макет: окна некуда ставить");
        }
        for name in layouts {
            registry.new_layout(name)?;
        }
        Ok(registry)
    }

    pub fn plugins(&self) -> &[&'static Plugin] {
        &self.plugins
    }

    /// Имена макетов из включённых плагинов.
    pub fn layouts(&self) -> Vec<&'static str> {
        self.plugins
            .iter()
            .filter(|p| p.layout().is_some())
            .map(|p| p.name())
            .collect()
    }

    pub fn check_layout(&self, name: &str) -> Result<()> {
        if self.layouts().contains(&name) {
            Ok(())
        } else {
            bail!("макета «{name}» нет; есть: {}", self.layouts().join(", "))
        }
    }

    /// Дополнения включённых плагинов, по одному на сеанс.
    pub fn new_extensions(&self) -> Result<Vec<Loaded>> {
        let names: Vec<&'static str> = self.plugins.iter().map(|p| p.name()).collect();
        let mut loaded = Vec::new();
        for name in names {
            loaded.extend(self.new_extension(name)?);
        }
        Ok(loaded)
    }

    /// Дополнение включённого плагина `name`; `None` — плагин без
    /// дополнения (только макет) или не включён.
    pub fn new_extension(&self, name: &str) -> Result<Option<Loaded>> {
        static GENERATION: AtomicU64 = AtomicU64::new(0);
        let Some(p) = self.plugins.iter().find(|p| p.name() == name) else {
            return Ok(None);
        };
        let Some(factory) = p.extension() else {
            return Ok(None);
        };
        let extension = factory(&self.settings[p.name()])
            .map_err(|e| anyhow!(e))
            .with_context(|| format!("настройки [{}]", p.name()))?;
        Ok(Some(Loaded {
            plugin: p.name(),
            extension,
            generation: GENERATION.fetch_add(1, Ordering::Relaxed),
        }))
    }

    /// Плагин, чьё дополнение выполняет действие `name`.
    pub fn action_owner(&self, name: &str) -> Option<&'static str> {
        self.plugins
            .iter()
            .find(|p| p.extension().is_some() && p.actions().contains(&name))
            .map(|p| p.name())
    }

    /// Знает ли какой-нибудь включённый плагин эту команду.
    pub fn knows_command(&self, name: &str) -> bool {
        self.plugins.iter().any(|p| p.commands().contains(&name))
    }

    /// Новая таблица макета `name`. Негодная — ошибка, и всё как было.
    pub fn set_layout_table(
        &mut self,
        name: &'static str,
        table: toml::Table,
    ) -> Result<&Settings> {
        let old = self.settings.insert(name, Settings::new(table));
        if let Err(e) = self.new_layout(name) {
            if let Some(old) = old {
                self.settings.insert(name, old);
            }
            return Err(e);
        }
        Ok(&self.settings[name])
    }

    pub fn new_layout(&self, name: &str) -> Result<Box<dyn Layout>> {
        self.check_layout(name)?;
        let plugin = self
            .plugins
            .iter()
            .find(|p| p.name() == name)
            .expect("проверено выше");
        let factory = plugin.layout().expect("проверено выше");
        factory(&self.settings[plugin.name()])
            .map_err(|e| anyhow!(e))
            .with_context(|| format!("настройки [{name}]"))
    }

    /// Сверяет [layout] с загруженными макетами. Недоступный макет (плагин
    /// выключен или не собран) заменяется с предупреждением, как и в [binds].
    pub fn resolve(&self, config: &LayoutConfig) -> Result<Layouts> {
        let available = self.layouts();
        let default = if available.contains(&config.default.as_str()) {
            config.default.clone()
        } else {
            let first = available[0];
            warn!(
                "[layout] default = «{}»: такого макета нет, беру «{first}»",
                config.default
            );
            first.to_string()
        };

        let mut cycle = Vec::new();
        for name in &config.cycle {
            if available.contains(&name.as_str()) {
                cycle.push(name.clone());
            } else {
                warn!("[layout] cycle: макета «{name}» нет, пропускаю");
            }
        }
        if cycle.is_empty() {
            cycle = available.iter().map(|s| s.to_string()).collect();
        }

        let mut workspaces = vec![default.clone(); WORKSPACES];
        for (key, name) in &config.workspaces {
            let n = key
                .parse::<usize>()
                .ok()
                .filter(|n| (1..=WORKSPACES).contains(n))
                .ok_or_else(|| {
                    anyhow!("[layout] workspaces: «{key}» — не номер стола от 1 до {WORKSPACES}")
                })?;
            if available.contains(&name.as_str()) {
                workspaces[n - 1] = name.clone();
            } else {
                warn!(
                    "[layout] workspaces: макета «{name}» для стола {n} нет, там будет макет по умолчанию"
                );
            }
        }
        Ok(Layouts {
            default,
            cycle,
            workspaces,
        })
    }
}

#[cfg(test)]
mod tests {
    use alchemist_api::{Kind, Settings};

    use super::{built, diff, missing};

    #[test]
    fn diff_tells_removed_and_added() {
        let (removed, added) = diff(
            &["scrolling", "special", "pin"],
            &["pin", "tiling", "scrolling"],
        );
        assert_eq!(removed, ["special"]);
        assert_eq!(added, ["tiling"]);
        assert_eq!(diff(&["a"], &["a"]), (vec![], vec![]));
    }

    /// Ручки сходятся с таблицей плагина: ключ есть (или его задают темой),
    /// значение по умолчанию подходит, а сама таблица разбирается.
    #[test]
    fn knobs_match_the_plugin_table() {
        for p in built() {
            let defaults = p.defaults();
            let mut seen = Vec::new();
            for knob in p.knobs() {
                assert!(
                    !seen.contains(&knob.key),
                    "{}.{} дважды",
                    p.name(),
                    knob.key
                );
                seen.push(knob.key);
                if let Kind::Number { min, max, step, .. } = knob.kind {
                    assert!(min < max && step > 0.0, "{}.{}", p.name(), knob.key);
                }
                match knob.read(&defaults) {
                    Some(value) => knob.check(value).unwrap(),
                    None => {
                        // Нет по умолчанию — значит, цвет берут из темы. Но
                        // ключ настоящий: плагин с ним создаётся.
                        assert_eq!(knob.kind, Kind::Color, "{}.{}", p.name(), knob.key);
                        let table = format!("{} = \"#102030\"", knob.key);
                        let own = Settings::new(toml::from_str(&table).unwrap());
                        assert!((p.extension().unwrap())(&own).is_ok(), "{table}");
                    }
                }
            }
            if let Some(layout) = p.layout() {
                assert!(layout(&defaults).is_ok(), "{}", p.name());
            }
        }
    }

    /// Новая таблица доходит до макета, а негодная ничего не портит.
    #[cfg(feature = "tiling")]
    #[test]
    fn layout_table_changes_live() {
        use alchemist_api::{Ctx, Rect, Size, WindowId, WindowInfo};
        let config: super::Config = toml::from_str(include_str!("../config.toml")).unwrap();
        let mut registry = super::Registry::load(&config).unwrap();
        let mut layout = registry.new_layout("tiling").unwrap();
        let size = |_: WindowId| Size::new(100, 100);
        let ctx = Ctx::new(Rect::new(0, 0, 1000, 800), None, &size);
        layout.add(&WindowInfo::new(WindowId(1)), &ctx);
        assert_eq!(layout.arrange(&ctx)[0].loc.x, 8);

        let table = |text: &str| toml::from_str::<toml::Table>(text).unwrap();
        let settings = registry.set_layout_table("tiling", table("gap = 40"));
        layout.configure(settings.unwrap()).unwrap();
        assert_eq!(layout.arrange(&ctx)[0].loc.x, 40);

        assert!(
            registry
                .set_layout_table("tiling", table("ratio = 5"))
                .is_err()
        );
        assert!(registry.new_layout("tiling").is_ok());
    }

    /// Каждый плагин из `plugins/` — либо в сборке, либо в списке
    /// несобранных: раздел «Плагины» в настройках показывает все.
    #[test]
    fn every_plugin_is_built_or_missing() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins");
        let mut on_disk: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        on_disk.sort();
        let mut known: Vec<String> = (built().iter().map(|p| p.name()))
            .chain(missing())
            .map(String::from)
            .collect();
        known.sort();
        assert_eq!(known, on_disk);
    }
}
