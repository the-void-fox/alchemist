//! «Движение» — один выбор на всё: проявиться, построением или ртутью. У
//! оболочки это `[appear]` темы, у окон — `window` плагинов `construct` и
//! `mercury` Alchemist. Своё у отдельных поверхностей («Вид» → «появление»)
//! выбор убирает: на то он и общий.

use mercurius::{
    shell::Shell,
    theme::{Appear, Look},
    ui::Ui,
    widget::Response,
    widgets::Choice,
};
use serde_json::{Value, json};

use super::{
    Plugins, RECHECK, Settings, Snapshot,
    animations::{Line, Store, line_view, set_choice},
    lists::{self, PluginInfo},
};

pub const ID: &str = "motion:look";

const LOOKS: [(&str, Look); 3] = [
    ("проявиться", Look::Fade),
    ("построением", Look::Construct),
    ("ртутью", Look::Mercury),
];

const SURFACES: [&str; 11] = [
    "settings",
    "lock",
    "launcher",
    "menu",
    "notification",
    "center",
    "osd",
    "bar",
    "page",
    "list",
    "widgets",
];

/// Плагины окон и вид, который каждый рисует.
const WINDOWS: [(&str, Look); 2] = [("construct", Look::Construct), ("mercury", Look::Mercury)];

/// Чем поверхность отвечает на общий выбор: экран блокировки не течёт
/// (его композитор ничем не накрывает), панель не строится.
fn fitting(surface: &str, look: Look) -> Look {
    match (surface, look) {
        ("lock", Look::Mercury) => Look::Construct,
        ("bar", Look::Construct) => Look::Fade,
        _ => look,
    }
}

/// Что выбрано у всех сразу; `None` — вразнобой. `windows` — вид окон,
/// если Alchemist его назвал.
fn common(appear: &Appear, windows: Option<Look>) -> Option<Look> {
    (LOOKS.into_iter().map(|(_, look)| look)).find(|&look| {
        SURFACES.iter().all(|s| appear.look(s) == fitting(s, look))
            && windows.is_none_or(|w| w == look)
    })
}

/// Что записать в Соль оболочки, чтобы всё стало `look`: ключ и значение;
/// `None` — забыть, в конфиге уже так.
fn shell_plan(look: Look, config: &Appear) -> Vec<(String, Option<Look>)> {
    let style = (
        "appear.style".to_owned(),
        (config.style != look).then_some(look),
    );
    let own = SURFACES.iter().map(|s| {
        let want = fitting(s, look);
        let got = config.own(s).unwrap_or(look);
        (format!("appear.{s}"), (got != want).then_some(want))
    });
    std::iter::once(style).chain(own).collect()
}

/// Значение ручки `window` плагина: Соль, потом конфиг и умолчание.
fn window_knob(plugin: &PluginInfo, salt: Option<&Value>) -> Option<bool> {
    let salted = salt.and_then(|s| s.get(&plugin.name)?.get("window")?.as_bool());
    salted.or_else(|| window_base(plugin))
}

fn window_base(plugin: &PluginInfo) -> Option<bool> {
    let knob = plugin.knobs.iter().find(|k| k.key == "window")?;
    knob.base()?.as_bool()
}

/// Вид окон сейчас. Включены оба — главнее построение, как у Alchemist.
fn windows_look(list: &[PluginInfo], salt: Option<&Value>) -> Look {
    WINDOWS
        .into_iter()
        .find(|(name, _)| {
            (list.iter().find(|p| p.name == *name))
                .is_some_and(|p| p.enabled && window_knob(p, salt) == Some(true))
        })
        .map_or(Look::Fade, |(_, look)| look)
}

impl Settings {
    pub(super) fn looks_view(&self, ui: &mut Ui, snap: &Snapshot) {
        let windows = match &self.plugins {
            Plugins::Ready(list) => Some(windows_look(list, snap.windows.as_ref())),
            _ => None,
        };
        let now = common(&ui.theme.appear, windows);
        let salted = snap.salt.has_any(&["appear"])
            || WINDOWS.iter().any(|(name, _)| {
                (snap.windows.as_ref())
                    .is_some_and(|w| w.pointer(&format!("/{name}/window")).is_some())
            });
        let help = match self.plugins {
            Plugins::Down(_) => "Только оболочка: Alchemist не отвечает",
            _ => "Окна, оболочка и всё внутри них",
        };
        let line = Line {
            id: ID,
            name: "Движение",
            help,
            salted,
            lock: None,
        };
        line_view(ui, self.narrow, line, |ui, _| {
            let mut labels: Vec<&str> = LOOKS.iter().map(|(label, _)| *label).collect();
            match LOOKS.iter().position(|(_, look)| Some(*look) == now) {
                Some(at) => {
                    ui.push_kept(Choice::new(ID, "Движение", &labels, at).quiet());
                    set_choice(ui, ID, at);
                }
                // Другой набор кнопок — другой виджет.
                None => {
                    labels.push("вразнобой");
                    let id = format!("{ID}:mixed");
                    ui.push(Choice::new(&id, "Движение", &labels, LOOKS.len()).quiet());
                }
            }
        });
    }

    /// Ответ строки. `true` — перестроить сразу.
    pub(super) fn looks_response(&mut self, shell: &mut Shell, response: &Response) -> bool {
        let look = match response {
            Response::Selected(i) => match LOOKS.get(*i) {
                Some((_, look)) => Some(*look),
                None => return false,
            },
            Response::Clicked => None,
            _ => return false,
        };
        self.set_look(look, &self.config_theme().appear);
        if matches!(self.plugins, Plugins::Ready(_)) {
            self.fetch_plugins(shell, Some(RECHECK));
        }
        false
    }

    /// Всё — видом `look`; `None` — как в конфиге `config`. Закреплённое в Nix
    /// остаётся как есть.
    fn set_look(&mut self, look: Option<Look>, config: &Appear) {
        let plan = match look {
            Some(look) => shell_plan(look, config),
            None => std::iter::once("style")
                .chain(SURFACES)
                .map(|s| (format!("appear.{s}"), None))
                .collect(),
        };
        let shell = plan
            .into_iter()
            .map(|(key, look)| (Store::Mercurius, key, look.map(|l| json!(l.name()))));
        let mut plan: Vec<(Store, String, Option<Value>)> = shell.collect();
        if let Plugins::Ready(list) = &self.plugins {
            for (name, own) in WINDOWS {
                let Some(plugin) = list.iter().find(|p| p.name == name && p.built) else {
                    continue;
                };
                let want = look.map(|look| look == own);
                // Выключенный плагин ничего не нарисует: включить.
                if want == Some(true)
                    && !plugin.enabled
                    && let Ok(on) = lists::toggled(list, name)
                {
                    plan.push((Store::Alchemist, "plugins".into(), Some(json!(on))));
                }
                let value = want.filter(|want| window_base(plugin) != Some(*want));
                plan.push((
                    Store::Alchemist,
                    format!("{name}.window"),
                    value.map(|on| json!(on)),
                ));
            }
        }
        let (mut failed, mut pinned) = (String::new(), false);
        for (store, key, value) in plan {
            if self.lock_of(store, &key).is_some() {
                pinned |= value.is_some();
                continue;
            }
            match value {
                Some(value) => self.put_to(store, &key, value),
                None => self.forget_in(store, &key),
            }
            if !self.status.is_empty() {
                failed = std::mem::take(&mut self.status);
            }
        }
        self.status = match (failed.is_empty(), pinned) {
            (false, _) => failed,
            (true, true) => "часть закреплена в Nix и осталась прежней".into(),
            (true, false) => String::new(),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::knobs;
    use mercurius::theme::Theme;

    fn plugins() -> Vec<PluginInfo> {
        let plugin = |name: &str, enabled: bool| PluginInfo {
            name: name.into(),
            about: String::new(),
            built: true,
            enabled,
            layout: false,
            extension: true,
            knobs: knobs::parse(vec![
                json!({"key": "window", "name": "Окна", "kind": "toggle", "default": false}),
            ]),
        };
        let mut layout = plugin("scrolling", true);
        layout.layout = true;
        vec![layout, plugin("construct", true), plugin("mercury", false)]
    }

    #[test]
    fn plan_makes_everything_the_same_and_writes_only_what_differs() {
        for config in [
            "",
            "[appear]\nstyle = \"mercury\"\nosd = \"fade\"\nbar = \"mercury\"",
        ] {
            let config = Theme::parse(Some(config)).unwrap().appear;
            for (_, look) in LOOKS {
                let mut appear = config.clone();
                for (key, value) in shell_plan(look, &config) {
                    let Some(value) = value else { continue };
                    let slot = match key.strip_prefix("appear.").unwrap() {
                        "style" => {
                            appear.style = value;
                            continue;
                        }
                        "settings" => &mut appear.settings,
                        "lock" => &mut appear.lock,
                        "launcher" => &mut appear.launcher,
                        "menu" => &mut appear.menu,
                        "notification" => &mut appear.notification,
                        "center" => &mut appear.center,
                        "osd" => &mut appear.osd,
                        "bar" => &mut appear.bar,
                        "page" => &mut appear.page,
                        "list" => &mut appear.list,
                        _ => &mut appear.widgets,
                    };
                    *slot = Some(value);
                }
                assert_eq!(common(&appear, None), Some(look));
            }
        }
        // Из коробки проявляется всё, кроме настроек и блокировки.
        let config = Theme::default().appear;
        assert_eq!(common(&config, None), None);
        let plan = shell_plan(Look::Construct, &config);
        let written: Vec<&str> = (plan.iter())
            .filter(|(_, v)| v.is_some())
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(written, ["appear.style", "appear.bar"]);
    }

    #[test]
    fn one_choice_reaches_the_shell_and_the_windows() {
        let dir = std::env::temp_dir().join(format!("mercurius-looks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut settings = Settings::new(None);
        settings.values = sal::Values::in_dir("mercurius", dir.clone()).ok();
        settings.alchemist = sal::Values::in_dir("alchemist", dir.clone()).ok();
        settings.plugins = Plugins::Ready(plugins());
        // Не из системы, где идёт тест.
        let config = Theme::default().appear;
        settings.put("appear.menu", "fade".into());
        settings.set_look(Some(Look::Mercury), &config);
        assert_eq!(settings.status, "");
        let shell = settings.values.as_ref().unwrap();
        assert_eq!(
            shell.get("appear.style").unwrap(),
            Some("mercury".to_owned())
        );
        assert_eq!(shell.get::<String>("appear.menu").unwrap(), None);
        let windows = settings.alchemist.as_ref().unwrap();
        assert_eq!(windows.get("mercury.window").unwrap(), Some(true));
        let on: Vec<String> = windows.get("plugins").unwrap().unwrap();
        assert!(
            on.contains(&"mercury".to_owned()),
            "включить плагин: {on:?}"
        );

        settings.set_look(Some(Look::Construct), &config);
        let windows = settings.alchemist.as_ref().unwrap();
        assert_eq!(windows.get("construct.window").unwrap(), Some(true));
        assert_eq!(windows.get::<bool>("mercury.window").unwrap(), None);

        settings.set_look(None, &config);
        let shell = settings.values.as_ref().unwrap();
        assert_eq!(shell.get::<String>("appear.style").unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_look_needs_the_plugin_on() {
        let mut list = plugins();
        let salt = json!({"mercury": {"window": true}});
        assert_eq!(
            windows_look(&list, Some(&salt)),
            Look::Fade,
            "плагин выключен"
        );
        list[2].enabled = true;
        assert_eq!(windows_look(&list, Some(&salt)), Look::Mercury);
        let both = json!({"mercury": {"window": true}, "construct": {"window": true}});
        assert_eq!(windows_look(&list, Some(&both)), Look::Construct);
    }
}
