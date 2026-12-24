//! Сочетания и действия: разбор `[binds]` и `[modes]`. Сочетание — клавиша,
//! кнопка мыши, шаг колеса или один модификатор (нажали и отпустили) с
//! модификаторами; срабатывает на нажатие или отпускание, может повторяться,
//! работать под блокировкой, отдавать нажатие и программе. Режим — свой
//! набор сочетаний вместо обычного, пока его не сменят (`mode`).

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
    /// Действие дополнения: плагин, имя, остаток строки.
    Plugin {
        plugin: &'static str,
        name: String,
        args: String,
    },
    /// Клавишу забрало дополнение (`Extension::key`): позвать его
    /// `key_taken`. В конфиге так не написать.
    KeyTaken {
        plugin: &'static str,
        key: String,
        modifiers: bool,
    },
    SetLayout(String),
    NextLayout,
    /// Раскладка клавиатуры: следующая, предыдущая или по номеру с нуля.
    KeyboardLayout(KeyboardLayout),
    /// Команда текущему макету.
    Layout(Command),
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
    /// Сочетания режима из `[modes]` вместо обычных; `None` — обычные.
    Mode(Option<String>),
    /// Программа в фокусе просит отключить сочетания (виртуальная машина):
    /// разрешить ей или вернуть сочетания себе.
    ShortcutsInhibit,
    /// Клавиша, когда ввод взяло дополнение (обзор). В конфиге так не
    /// написать.
    Grabbed {
        key: String,
        pressed: bool,
        modifiers: Mods,
    },
}

/// Какую раскладку клавиатуры включить.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardLayout {
    Next,
    Prev,
    /// Номер с нуля, в порядке `xkb-layout`.
    Number(u32),
}

/// Что нажали.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Trigger {
    Key(Keysym),
    /// Кнопка мыши: код из linux/input-event-codes.h.
    Button(u32),
    /// Шаг колеса мыши.
    Wheel(Wheel),
    /// Модификатор нажали и отпустили, ничего не нажав между.
    Tap(Mods),
}

/// Куда крутнули колесо.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Wheel {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Debug)]
pub struct Bind {
    pub mods: Mods,
    pub trigger: Trigger,
    /// Действия по очереди.
    pub actions: Vec<Action>,
    /// Сработать, когда отпустят, а не когда нажмут.
    pub release: bool,
    /// Повторять, пока клавиша зажата (как буква в тексте).
    pub repeat: bool,
    /// Работать и под блокировкой: громкость, яркость.
    pub locked: bool,
    /// Нажатие получает и программа.
    pub pass: bool,
    /// Программа в фокусе может его отключить (keyboard-shortcuts-inhibit).
    pub inhibitable: bool,
}

/// Все сочетания: обычные и по режимам.
#[derive(Clone, Debug, Default)]
pub struct Binds {
    pub main: Vec<Bind>,
    pub modes: BTreeMap<String, Vec<Bind>>,
}

impl Binds {
    /// Сочетания режима `mode`; `None` или режима нет — обычные.
    pub fn active(&self, mode: Option<&str>) -> &[Bind] {
        mode.and_then(|m| self.modes.get(m)).unwrap_or(&self.main)
    }

    pub fn len(&self) -> usize {
        self.main.len() + self.modes.values().map(Vec::len).sum::<usize>()
    }
}

/// Таблица сочетаний из конфига: ключ — сочетание, значение — действие
/// строкой, список действий или таблица с `action` и флагами.
pub type Table = BTreeMap<String, toml::Value>;

/// Разбирает `[binds]` и `[modes]`. Ошибка в записи останавливает запуск.
/// Сочетание, которое ссылается на незагруженный плагин (его выключили или
/// не собрали), пропускается с предупреждением: так конфиг по умолчанию
/// работает с любым набором плагинов.
pub fn parse(
    binds: &Table,
    modes: &BTreeMap<String, Table>,
    modkey: Mods,
    registry: &Registry,
) -> Result<Binds> {
    if modes.contains_key("default") {
        bail!("[modes.default]: так зовётся обычный набор — [binds]");
    }
    let mut out = Binds {
        main: parse_table("[binds]", binds, modkey, registry)?,
        modes: BTreeMap::new(),
    };
    for (name, table) in modes {
        let section = format!("[modes.{name}]");
        let binds = parse_table(&section, table, modkey, registry)?;
        // Из режима должен быть выход, иначе клавиатура в нём застрянет.
        let leaves = binds
            .iter()
            .flat_map(|b| &b.actions)
            .any(|a| matches!(a, Action::Mode(to) if to.as_deref() != Some(name.as_str())));
        if !leaves {
            bail!("{section}: нет выхода — нужно сочетание с «mode» или «mode default»");
        }
        out.modes.insert(name.clone(), binds);
    }
    for bind in out.main.iter().chain(out.modes.values().flatten()) {
        for action in &bind.actions {
            if let Action::Mode(Some(name)) = action
                && !out.modes.contains_key(name)
            {
                bail!("«mode {name}»: режима нет в [modes]");
            }
        }
    }
    Ok(out)
}

fn parse_table(
    section: &str,
    binds: &Table,
    modkey: Mods,
    registry: &Registry,
) -> Result<Vec<Bind>> {
    let mut seen: HashMap<(Mods, Trigger), &str> = HashMap::new();
    let mut out = Vec::with_capacity(binds.len());
    for (keys, value) in binds {
        let (mods, trigger) =
            parse_keys(keys, modkey).with_context(|| format!("{section} «{keys}»"))?;
        if let Some(&other) = seen.get(&(mods, trigger)) {
            // Совпали только потому, что Mod сейчас — тот же Alt (вложенный
            // режим): первое остаётся, второе пропускается.
            if uses_mod(other) != uses_mod(keys) {
                warn!("{section} «{keys}» пропущено: с этим Mod — то же, что «{other}»");
                continue;
            }
            bail!("{section}: «{other}» и «{keys}» — одно и то же сочетание");
        }
        seen.insert((mods, trigger), keys);
        let bind = parse_bind(mods, trigger, value, registry)
            .with_context(|| format!("{section} «{keys}»"))?;
        if let Some(why) = bind
            .actions
            .iter()
            .find_map(|a| available(a, registry).err())
        {
            warn!("{section} «{keys}» пропущено: {why}");
            continue;
        }
        out.push(bind);
    }
    Ok(out)
}

/// Значение сочетания: «close», ["mode default", "close"] или
/// { action = …, release = true, … }.
fn parse_bind(
    mods: Mods,
    trigger: Trigger,
    value: &toml::Value,
    registry: &Registry,
) -> Result<Bind> {
    const KEYS: &str = "action, release, repeat, locked, pass, allow-inhibit";
    let mut bind = Bind {
        mods,
        trigger,
        actions: Vec::new(),
        release: matches!(trigger, Trigger::Tap(_)),
        repeat: false,
        locked: false,
        pass: false,
        inhibitable: true,
    };
    let actions = match value {
        toml::Value::Table(table) => {
            for (key, value) in table {
                let flag = || {
                    value
                        .as_bool()
                        .with_context(|| format!("«{key}» — true или false"))
                };
                match key.as_str() {
                    "action" => {}
                    "release" => bind.release = flag()?,
                    "repeat" => bind.repeat = flag()?,
                    "locked" => bind.locked = flag()?,
                    "pass" => bind.pass = flag()?,
                    "allow-inhibit" => bind.inhibitable = flag()?,
                    other => bail!("«{other}» — не знаю; есть {KEYS}"),
                }
            }
            table.get("action").context("нет action")?
        }
        other => other,
    };
    let actions: Vec<&str> = match actions {
        toml::Value::String(s) => vec![s],
        toml::Value::Array(list) => list
            .iter()
            .map(|a| a.as_str().context("действия в списке — строки"))
            .collect::<Result<_>>()?,
        _ => bail!("действие — строка, список строк или таблица {{ action = … }} ({KEYS})"),
    };
    if actions.is_empty() {
        bail!("пустой список действий");
    }
    for action in actions {
        let parsed = parse_action(action)
            .map(|parsed| resolve(action, parsed, registry))
            .with_context(|| format!("«{action}»"))?;
        bind.actions.push(parsed);
    }
    match trigger {
        Trigger::Tap(_) if !bind.release => {
            bail!("один модификатор срабатывает только на отпускание")
        }
        Trigger::Wheel(_) if bind.release => bail!("у колеса нет отпускания"),
        Trigger::Key(_) => {}
        _ if bind.repeat => bail!("повторяются только клавиши"),
        _ => {}
    }
    if bind.release && bind.repeat {
        bail!("release и repeat вместе не бывают: повтор идёт, пока клавиша зажата");
    }
    Ok(bind)
}

/// Действие строкой, как в [binds], — для IPC. Действие незагруженного
/// плагина — ошибка, а не пропуск.
#[cfg(feature = "ipc")]
pub fn action(s: &str, registry: &Registry) -> Result<Action> {
    let action = resolve(s, parse_action(s)?, registry);
    available(&action, registry).map_err(anyhow::Error::msg)?;
    Ok(action)
}

/// Команда, которой нет у ядра, — действие дополнения, если оно так
/// называется (`special music amberol`). Остаток строки — ему целиком.
fn resolve(s: &str, action: Action, registry: &Registry) -> Action {
    match action {
        Action::Layout(Command::Custom { name, args }) => match registry.action_owner(&name) {
            Some(plugin) => Action::Plugin {
                plugin,
                args: s.trim_start()[name.len()..].trim().to_string(),
                name,
            },
            None => Action::Layout(Command::Custom { name, args }),
        },
        other => other,
    }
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

/// Есть ли в сочетании «Mod».
fn uses_mod(keys: &str) -> bool {
    keys.split('+')
        .any(|part| part.trim().eq_ignore_ascii_case("mod"))
}

/// Модификатор по имени из конфига.
fn modifier_named(name: &str, modkey: Mods) -> Option<Mods> {
    let one = |f: fn(&mut Mods)| {
        let mut m = Mods::default();
        f(&mut m);
        Some(m)
    };
    match name.to_ascii_lowercase().as_str() {
        "mod" => Some(modkey),
        "super" | "logo" | "win" => one(|m| m.logo = true),
        "alt" => one(|m| m.alt = true),
        "ctrl" | "control" => one(|m| m.ctrl = true),
        "shift" => one(|m| m.shift = true),
        _ => None,
    }
}

/// Какой модификатор даёт клавиша `sym`, если она модификатор.
pub fn modifier_key(sym: Keysym) -> Option<Mods> {
    let mut m = Mods::default();
    match sym {
        Keysym::Super_L | Keysym::Super_R => m.logo = true,
        Keysym::Alt_L | Keysym::Alt_R | Keysym::Meta_L | Keysym::Meta_R => m.alt = true,
        Keysym::Control_L | Keysym::Control_R => m.ctrl = true,
        Keysym::Shift_L | Keysym::Shift_R => m.shift = true,
        _ => return None,
    }
    Some(m)
}

/// Кнопки мыши по имени (linux/input-event-codes.h): Back и Forward —
/// боковые.
const BUTTONS: [(&str, u32); 5] = [
    ("mouseleft", 0x110),
    ("mouseright", 0x111),
    ("mousemiddle", 0x112),
    ("mouseback", 0x113),
    ("mouseforward", 0x114),
];

const WHEEL: [(&str, Wheel); 4] = [
    ("wheelscrollup", Wheel::Up),
    ("wheelscrolldown", Wheel::Down),
    ("wheelscrollleft", Wheel::Left),
    ("wheelscrollright", Wheel::Right),
];

/// «Mod+Shift+Q» → модификаторы и что нажать. Клавиши называются по xkb
/// (Return, Left, Equal, 1, q), регистр не важен; кнопки мыши — MouseLeft,
/// MouseRight, MouseMiddle, MouseBack, MouseForward; колесо —
/// WheelScrollUp/Down/Left/Right; модификатор один («Super», «Mod») —
/// нажать и отпустить его. Сочетания работают в любой раскладке: клавиша
/// сверяется по её латинскому значению.
fn parse_keys(s: &str, modkey: Mods) -> Result<(Mods, Trigger)> {
    let parts: Vec<&str> = s.split('+').map(str::trim).collect();
    let Some((key, modifiers)) = parts.split_last() else {
        bail!("пустое сочетание");
    };
    let mut mods = Mods::default();
    for m in modifiers {
        let add = modifier_named(m, modkey)
            .with_context(|| format!("«{m}» — не модификатор: Mod, Super, Alt, Ctrl, Shift"))?;
        mods = mods.union(add);
    }
    if let Some(tap) = modifier_named(key, modkey) {
        if !modifiers.is_empty() {
            bail!("модификатор нажимают один: «{key}», без других");
        }
        return Ok((mods, Trigger::Tap(tap)));
    }
    let lower = key.to_ascii_lowercase();
    if let Some((_, code)) = BUTTONS.iter().find(|(name, _)| *name == lower) {
        return Ok((mods, Trigger::Button(*code)));
    }
    if let Some((_, wheel)) = WHEEL.iter().find(|(name, _)| *name == lower) {
        return Ok((mods, Trigger::Wheel(*wheel)));
    }
    let sym = xkb::keysym_from_name(key, xkb::KEYSYM_CASE_INSENSITIVE);
    if sym == Keysym::NoSymbol {
        bail!("клавиши «{key}» нет в xkb");
    }
    Ok((mods, Trigger::Key(sym)))
}

/// Действие ли это ядра (а не команда макета или дополнения).
pub fn is_core_action(name: &str) -> bool {
    !matches!(
        parse_action(name),
        Ok(Action::Layout(Command::Custom { .. }))
    )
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
        "keyboard-layout" => Action::KeyboardLayout(match one()? {
            "next" => KeyboardLayout::Next,
            "prev" => KeyboardLayout::Prev,
            n => {
                let n: u32 = n.parse().ok().filter(|&n| n >= 1).with_context(|| {
                    "раскладка — next, prev или номер с 1 в порядке xkb-layout".to_string()
                })?;
                KeyboardLayout::Number(n - 1)
            }
        }),
        "screen-off" => none().map(|_| Action::ScreenOff)?,
        "fullscreen" => none().map(|_| Action::Fullscreen)?,
        "maximize" => none().map(|_| Action::Maximize)?,
        "float" => none().map(|_| Action::Float)?,
        "focus-panel" => none().map(|_| Action::FocusPanel)?,
        "shortcuts-inhibit" => none().map(|_| Action::ShortcutsInhibit)?,
        "mode" => match args.as_slice() {
            [] => Action::Mode(None),
            [name] if name == "default" => Action::Mode(None),
            [name] => Action::Mode(Some(name.clone())),
            _ => bail!("«mode» ждёт имя режима из [modes] или default"),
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
        assert_eq!(key, Trigger::Key(Keysym::q));
        assert_eq!(
            parse_keys("Super+Return", ALT).unwrap(),
            (
                Mods {
                    logo: true,
                    ..Mods::default()
                },
                Trigger::Key(Keysym::Return)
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
            parse_action("focus left").unwrap(),
            Action::Layout(Command::Focus(Direction::Left))
        );
        assert!(parse_action("focus sideways").is_err());
        assert!(parse_action("close now").is_err());
    }

    fn table(toml: &str) -> Table {
        toml::from_str(toml).unwrap()
    }

    fn modes(toml: &str) -> BTreeMap<String, Table> {
        toml::from_str(toml).unwrap()
    }

    fn one(toml: &str) -> Result<Bind> {
        let binds = parse(&table(toml), &BTreeMap::new(), ALT, &registry())?;
        Ok(binds.main.into_iter().next().expect("одно сочетание"))
    }

    #[test]
    fn binds_to_missing_plugins_are_skipped() {
        let binds = table(
            r#"
            "Mod+Q" = "close"
            "Mod+A" = "consum"
            "Mod+B" = "layout nonexistent"
            "Mod+C" = ["close", "consum"]
            "#,
        );
        let parsed = parse(&binds, &BTreeMap::new(), ALT, &registry()).unwrap();
        assert_eq!(parsed.main.len(), 1);
        assert_eq!(parsed.main[0].actions, [Action::Close]);
    }

    #[test]
    fn duplicate_combos_are_rejected() {
        let binds = table(
            r#"
            "Alt+Q" = "close"
            "alt+q" = "quit"
            "#,
        );
        assert!(parse(&binds, &BTreeMap::new(), ALT, &registry()).is_err());
        // Совпали только из-за того, что Mod — Alt: второе пропущено.
        let binds = table(
            r#"
            "Alt+Q" = "close"
            "Mod+Q" = "quit"
            "#,
        );
        let parsed = parse(&binds, &BTreeMap::new(), ALT, &registry()).unwrap();
        assert_eq!(parsed.main.len(), 1);
        assert_eq!(parsed.main[0].actions, [Action::Close]);
    }

    #[test]
    fn buttons_wheel_and_a_lone_modifier() {
        assert_eq!(
            parse_keys("Mod+MouseMiddle", ALT).unwrap(),
            (ALT, Trigger::Button(0x112))
        );
        assert_eq!(
            parse_keys("Mod+WheelScrollDown", ALT).unwrap(),
            (ALT, Trigger::Wheel(Wheel::Down))
        );
        assert_eq!(
            parse_keys("Mod", ALT).unwrap(),
            (Mods::default(), Trigger::Tap(ALT))
        );
        assert!(parse_keys("Ctrl+Super", ALT).is_err());
        // Один модификатор срабатывает, когда его отпустят.
        assert!(one(r#""Super" = "close""#).unwrap().release);
        assert!(one(r#""Super" = { action = "close", release = false }"#).is_err());
    }

    #[test]
    fn flags_and_action_lists() {
        let bind = one(r#""Mod+Equal" = { action = "grow +0.1", repeat = true }"#).unwrap();
        assert!(bind.repeat && !bind.release && bind.inhibitable && !bind.locked);
        let bind = one(
            r#""XF86AudioMute" = { action = ["close", "quit"], locked = true, pass = true, allow-inhibit = false }"#,
        )
        .unwrap();
        assert_eq!(bind.actions, [Action::Close, Action::Quit]);
        assert!(bind.locked && bind.pass && !bind.inhibitable);
        assert!(one(r#""Mod+Q" = { action = "close", sometimes = true }"#).is_err());
        assert!(one(r#""Mod+Q" = { release = true }"#).is_err());
        assert!(one(r#""Mod+Q" = []"#).is_err());
        assert!(one(r#""Mod+Q" = { action = "close", release = true, repeat = true }"#).is_err());
        assert!(one(r#""Mod+MouseLeft" = { action = "close", repeat = true }"#).is_err());
        assert!(one(r#""Mod+WheelScrollUp" = { action = "close", release = true }"#).is_err());
    }

    #[test]
    fn modes_need_a_way_out_and_must_exist() {
        let binds = table(r#""Mod+R" = "mode resize""#);
        let resize = modes(
            r#"
            [resize]
            "Left" = "grow -0.1"
            "Escape" = "mode"
            "#,
        );
        let parsed = parse(&binds, &resize, ALT, &registry()).unwrap();
        assert_eq!(
            parsed.main[0].actions,
            [Action::Mode(Some("resize".into()))]
        );
        assert_eq!(parsed.active(Some("resize")).len(), 2);
        assert_eq!(parsed.active(None).len(), 1);
        assert_eq!(parsed.len(), 3);

        let stuck = modes(
            r#"
            [resize]
            "Left" = "grow -0.1"
            "Escape" = "mode resize"
            "#,
        );
        assert!(parse(&binds, &stuck, ALT, &registry()).is_err());
        assert!(parse(&binds, &BTreeMap::new(), ALT, &registry()).is_err());
        let default = modes("[default]\n\"Escape\" = \"mode\"");
        assert!(parse(&Table::new(), &default, ALT, &registry()).is_err());
    }

    #[test]
    fn default_binds_all_work_with_all_plugins() {
        let config = crate::config::merge(None).unwrap();
        let modkey = modifier(config.input.modifier, false);
        let binds = parse(&config.binds, &config.modes, modkey, &registry()).unwrap();
        assert_eq!(
            binds.len(),
            config.binds.len() + config.modes.values().map(|m| m.len()).sum::<usize>()
        );
        // Во вложенном режиме Mod — Alt: Mod+Tab и Mod+` совпали с Alt+Tab
        // и Alt+` переключателя и пропущены, остальное работает.
        let nested = parse(&config.binds, &config.modes, ALT, &registry()).unwrap();
        assert_eq!(nested.len(), binds.len() - 2);
    }
}
