//! Сочетания клавиш и действия.

use std::collections::{BTreeMap, HashMap};

use alchemist_api::Command;
use anyhow::{Context, Result, bail};
use smithay::input::keyboard::{Keysym, ModifiersState, xkb};
use tracing::warn;

use crate::{config::Modifier, plugins::Registry, state::WORKSPACES};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
}

impl Mods {
    fn union(self, other: Mods) -> Mods {
        Mods {
            ctrl: self.ctrl || other.ctrl,
            alt: self.alt || other.alt,
            shift: self.shift || other.shift,
            logo: self.logo || other.logo,
        }
    }
}

impl From<&ModifiersState> for Mods {
    fn from(m: &ModifiersState) -> Self {
        Mods {
            ctrl: m.ctrl,
            alt: m.alt,
            shift: m.shift,
            logo: m.logo,
        }
    }
}

/// Какая клавиша стоит за «Mod».
pub fn modifier(choice: Modifier, nested: bool) -> Mods {
    let alt = Mods {
        alt: true,
        ..Mods::default()
    };
    let logo = Mods {
        logo: true,
        ..Mods::default()
    };
    match choice {
        Modifier::Auto if nested => alt,
        Modifier::Auto | Modifier::Super => logo,
        Modifier::Alt => alt,
        Modifier::Ctrl => Mods {
            ctrl: true,
            ..Mods::default()
        },
    }
}

/// Имя спецстола, если в действии его не назвали.
pub const SPECIAL: &str = "scratch";

/// Какой стол: по номеру или от открытого.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Номер с нуля.
    Number(usize),
    /// Следующий (`step` = 1) или предыдущий (-1); `occupied` — пропуская
    /// пустые.
    Step { step: isize, occupied: bool },
    /// Открытый до этого.
    Back,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Spawn(String),
    Close,
    Quit,
    Workspace(Target),
    /// Окно в фокусе — на стол; `follow` — открыть стол следом (нет — как
    /// в `[workspaces]`).
    MoveToWorkspace(Target, Option<bool>),
    /// Окно в фокусе — на всех столах своего монитора; ещё раз — обратно.
    Pin,
    /// Показать спецстол на мониторе в фокусе или спрятать. Спецстол
    /// пуст — запустить `command`: окно откроется на нём.
    Special {
        name: String,
        command: Option<String>,
    },
    /// Окно в фокусе — на спецстол, не показывая его; окно со спецстола —
    /// обратно на открытый стол монитора.
    MoveToSpecial(String),
    /// Окно со спецстола — на открытый стол монитора; не со спецстола —
    /// ничего.
    MoveFromSpecial,
    SetLayout(String),
    NextLayout,
    /// Команда текущему макету.
    Layout(Command),
    /// Запустить блокировщик из [idle] lock-command.
    Lock,
    /// Погасить мониторы до первого движения мыши или клавиши.
    ScreenOff,
    /// Окно в фокусе — во весь монитор поверх панелей; ещё раз — обратно.
    Fullscreen,
    /// Окно в фокусе — на всё место без панелей; ещё раз — обратно.
    Maximize,
    /// Окно в фокусе — плавать поверх макета; ещё раз — обратно в макет.
    Float,
    /// Клавиатура — следующей панели, которая её берёт; после последней —
    /// обратно окну.
    FocusPanel,
    /// Перейти на виртуальную консоль. В конфиге его нет: Ctrl+Alt+F1…F12
    /// работают всегда, чтобы из сеанса можно было уйти, что бы ни случилось.
    SwitchVt(i32),
}

#[derive(Clone, Debug)]
pub struct Bind {
    pub mods: Mods,
    pub key: Keysym,
    pub action: Action,
}

/// Разбирает таблицу [binds]. Ошибка в записи останавливает запуск. Сочетание,
/// которое ссылается на незагруженный плагин (его выключили или не собрали),
/// пропускается с предупреждением: так конфиг по умолчанию работает с любым
/// набором плагинов.
pub fn parse(
    binds: &BTreeMap<String, String>,
    modkey: Mods,
    registry: &Registry,
) -> Result<Vec<Bind>> {
    let mut seen: HashMap<(Mods, Keysym), &str> = HashMap::new();
    let mut out = Vec::with_capacity(binds.len());
    for (keys, action) in binds {
        let (mods, key) = parse_keys(keys, modkey).with_context(|| format!("[binds] «{keys}»"))?;
        if let Some(other) = seen.insert((mods, key), keys) {
            bail!("[binds]: «{other}» и «{keys}» — одно и то же сочетание");
        }
        let action =
            parse_action(action).with_context(|| format!("[binds] «{keys}» = «{action}»"))?;
        if let Err(why) = available(&action, registry) {
            warn!("[binds] «{keys}» пропущено: {why}");
            continue;
        }
        out.push(Bind { mods, key, action });
    }
    Ok(out)
}

/// Действие строкой, как в [binds], — для IPC. Действие незагруженного
/// плагина — ошибка, а не пропуск.
pub fn action(s: &str, registry: &Registry) -> Result<Action> {
    let action = parse_action(s)?;
    available(&action, registry).map_err(anyhow::Error::msg)?;
    Ok(action)
}

/// Есть ли загруженный плагин, который выполнит это действие.
fn available(action: &Action, registry: &Registry) -> Result<(), String> {
    match action {
        Action::SetLayout(name) => registry.check_layout(name).map_err(|e| e.to_string()),
        Action::Layout(Command::Custom { name, .. }) if !registry.knows_command(name) => Err(
            format!("команду «{name}» не знает ни один загруженный плагин"),
        ),
        _ => Ok(()),
    }
}

/// «Mod+Shift+Q» → модификаторы и клавиша. Клавиши называются по xkb
/// (Return, Left, Equal, 1, q), регистр не важен. Сочетания работают в любой
/// раскладке: клавиша сверяется по её латинскому значению.
fn parse_keys(s: &str, modkey: Mods) -> Result<(Mods, Keysym)> {
    let parts: Vec<&str> = s.split('+').map(str::trim).collect();
    let Some((key, modifiers)) = parts.split_last() else {
        bail!("пустое сочетание");
    };
    let mut mods = Mods::default();
    for m in modifiers {
        let add = match m.to_ascii_lowercase().as_str() {
            "mod" => modkey,
            "super" | "logo" | "win" => Mods {
                logo: true,
                ..Mods::default()
            },
            "alt" => Mods {
                alt: true,
                ..Mods::default()
            },
            "ctrl" | "control" => Mods {
                ctrl: true,
                ..Mods::default()
            },
            "shift" => Mods {
                shift: true,
                ..Mods::default()
            },
            other => bail!("«{other}» — не модификатор: Mod, Super, Alt, Ctrl, Shift"),
        };
        mods = mods.union(add);
    }
    let sym = xkb::keysym_from_name(key, xkb::KEYSYM_CASE_INSENSITIVE);
    if sym == Keysym::NoSymbol {
        bail!("клавиши «{key}» нет в xkb");
    }
    Ok((mods, sym))
}

fn parse_action(s: &str) -> Result<Action> {
    let mut words = s.split_whitespace();
    let Some(name) = words.next() else {
        bail!("пустое действие");
    };
    let args: Vec<String> = words.map(String::from).collect();
    let one = || match args.as_slice() {
        [arg] => Ok(arg.as_str()),
        _ => bail!("«{name}» ждёт один аргумент"),
    };
    let none = || match args.as_slice() {
        [] => Ok(()),
        _ => bail!("у «{name}» нет аргументов"),
    };
    let target = |arg: &str| -> Result<Target> {
        let step = |step, occupied| Target::Step { step, occupied };
        Ok(match arg {
            "next" => step(1, false),
            "prev" => step(-1, false),
            "next-occupied" => step(1, true),
            "prev-occupied" => step(-1, true),
            "back" => Target::Back,
            n => {
                let n: usize = n.parse().with_context(|| {
                    format!(
                        "стол — номер от 1 до {WORKSPACES} или next, prev, next-occupied, \
                         prev-occupied, back"
                    )
                })?;
                if !(1..=WORKSPACES).contains(&n) {
                    bail!("столы — от 1 до {WORKSPACES}");
                }
                Target::Number(n - 1)
            }
        })
    };

    Ok(match name {
        "spawn" => {
            let command = s.trim_start()["spawn".len()..].trim();
            if command.is_empty() {
                bail!("«spawn» без команды");
            }
            Action::Spawn(command.into())
        }
        "close" => none().map(|_| Action::Close)?,
        "quit" => none().map(|_| Action::Quit)?,
        "layout-next" => none().map(|_| Action::NextLayout)?,
        "lock" => none().map(|_| Action::Lock)?,
        "screen-off" => none().map(|_| Action::ScreenOff)?,
        "fullscreen" => none().map(|_| Action::Fullscreen)?,
        "maximize" => none().map(|_| Action::Maximize)?,
        "float" => none().map(|_| Action::Float)?,
        "focus-panel" => none().map(|_| Action::FocusPanel)?,
        "pin" => none().map(|_| Action::Pin)?,
        "special" => {
            // Имя, а после него — команда целиком, как у spawn.
            let rest = s.trim_start()["special".len()..].trim();
            let (name, command) = match rest.split_once(char::is_whitespace) {
                Some((name, command)) => (name, Some(command.trim().to_string())),
                None if rest.is_empty() => (SPECIAL, None),
                None => (rest, None),
            };
            Action::Special {
                name: name.into(),
                command,
            }
        }
        "move-from-special" => none().map(|_| Action::MoveFromSpecial)?,
        "move-to-special" => match args.as_slice() {
            [] => Action::MoveToSpecial(SPECIAL.into()),
            [name] => Action::MoveToSpecial(name.clone()),
            _ => bail!("«move-to-special» ждёт имя спецстола или ничего"),
        },
        "workspace" => Action::Workspace(target(one()?)?),
        "move-to-workspace" => match args.as_slice() {
            [to] => Action::MoveToWorkspace(target(to)?, None),
            [to, follow] => {
                let follow = match follow.as_str() {
                    "follow" => true,
                    "stay" => false,
                    other => bail!("«{other}»: после стола — follow или stay"),
                };
                Action::MoveToWorkspace(target(to)?, Some(follow))
            }
            _ => bail!("«move-to-workspace» ждёт стол и, если нужно, follow или stay"),
        },
        "layout" => Action::SetLayout(one()?.into()),
        "focus" => Action::Layout(Command::Focus(one()?.parse().map_err(anyhow::Error::msg)?)),
        "move" => Action::Layout(Command::Move(one()?.parse().map_err(anyhow::Error::msg)?)),
        _ => Action::Layout(Command::Custom {
            name: name.into(),
            args,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alchemist_api::Direction;

    fn registry() -> Registry {
        Registry::load(&crate::config::merge(None).unwrap()).unwrap()
    }

    const ALT: Mods = Mods {
        ctrl: false,
        alt: true,
        shift: false,
        logo: false,
    };

    #[test]
    fn keys_are_case_insensitive_and_mod_resolves() {
        let (mods, key) = parse_keys("Mod+Shift+q", ALT).unwrap();
        assert_eq!(
            mods,
            Mods {
                alt: true,
                shift: true,
                ..Mods::default()
            }
        );
        assert_eq!(key, Keysym::q);
        assert_eq!(
            parse_keys("Super+Return", ALT).unwrap(),
            (
                Mods {
                    logo: true,
                    ..Mods::default()
                },
                Keysym::Return
            )
        );
        assert!(parse_keys("Hyper+Q", ALT).is_err());
        assert!(parse_keys("Mod+NoSuchKey", ALT).is_err());
    }

    #[test]
    fn actions() {
        assert_eq!(
            parse_action("spawn  foot --server").unwrap(),
            Action::Spawn("foot --server".into())
        );
        assert_eq!(
            parse_action("workspace 3").unwrap(),
            Action::Workspace(Target::Number(2))
        );
        assert!(parse_action("workspace 10").is_err());
        assert!(parse_action("workspace sideways").is_err());
        assert_eq!(
            parse_action("workspace prev-occupied").unwrap(),
            Action::Workspace(Target::Step {
                step: -1,
                occupied: true
            })
        );
        assert_eq!(
            parse_action("move-to-workspace next follow").unwrap(),
            Action::MoveToWorkspace(
                Target::Step {
                    step: 1,
                    occupied: false
                },
                Some(true)
            )
        );
        assert_eq!(
            parse_action("move-to-workspace back").unwrap(),
            Action::MoveToWorkspace(Target::Back, None)
        );
        assert!(parse_action("move-to-workspace 2 now").is_err());
        assert_eq!(
            parse_action("special").unwrap(),
            Action::Special {
                name: SPECIAL.into(),
                command: None
            }
        );
        assert_eq!(
            parse_action("special music  amberol --new-window").unwrap(),
            Action::Special {
                name: "music".into(),
                command: Some("amberol --new-window".into())
            }
        );
        assert_eq!(
            parse_action("move-to-special notes").unwrap(),
            Action::MoveToSpecial("notes".into())
        );
        assert!(parse_action("move-to-special a b").is_err());
        assert_eq!(
            parse_action("focus left").unwrap(),
            Action::Layout(Command::Focus(Direction::Left))
        );
        assert!(parse_action("focus sideways").is_err());
        assert!(parse_action("close now").is_err());
    }

    #[test]
    fn binds_to_missing_plugins_are_skipped() {
        let binds = BTreeMap::from([
            ("Mod+Q".to_string(), "close".to_string()),
            ("Mod+A".to_string(), "consum".to_string()),
            ("Mod+B".to_string(), "layout nonexistent".to_string()),
        ]);
        let parsed = parse(&binds, ALT, &registry()).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].action, Action::Close);
    }

    #[test]
    fn duplicate_combos_are_rejected() {
        let binds = BTreeMap::from([
            ("Mod+Q".to_string(), "close".to_string()),
            ("Alt+q".to_string(), "quit".to_string()),
        ]);
        assert!(parse(&binds, ALT, &registry()).is_err());
    }

    #[test]
    fn default_binds_all_work_with_all_plugins() {
        let config = crate::config::merge(None).unwrap();
        let binds = parse(&config.binds, ALT, &registry()).unwrap();
        assert_eq!(binds.len(), config.binds.len());
    }
}
