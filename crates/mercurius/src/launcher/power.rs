//! Система: заблокировать, погасить экран, сон, перезагрузка, выключение,
//! выход из сеанса. Находятся по имени, по-русски и по-английски. Опасное
//! (выключить, перезагрузить, выйти) лаунчер переспрашивает.

use super::{
    Provider,
    item::{Action, Icon, Item, score},
};

struct Entry {
    title: &'static str,
    subtitle: &'static str,
    glyph: &'static str,
    /// Ещё слова, по которым находится.
    words: &'static [&'static str],
    action: fn() -> Action,
    confirm: bool,
}

fn alchemist_or(action: &'static str, fallback: &'static str) -> Action {
    if crate::alchemist::socket().is_some() {
        Action::Alchemist(action.into())
    } else {
        Action::Shell {
            command: fallback.into(),
            terminal: false,
        }
    }
}

fn shell(command: &str) -> Action {
    Action::Shell {
        command: command.into(),
        terminal: false,
    }
}

const ENTRIES: &[Entry] = &[
    Entry {
        title: "Заблокировать",
        subtitle: "Экран блокировки",
        glyph: "🜔",
        words: &["lock", "блок", "замок"],
        action: || alchemist_or("lock", "loginctl lock-session"),
        confirm: false,
    },
    Entry {
        title: "Погасить экран",
        subtitle: "До первого движения мыши",
        glyph: "🜄",
        words: &["screen off", "dpms", "монитор", "экран"],
        action: || alchemist_or("screen-off", "true"),
        confirm: false,
    },
    Entry {
        title: "Сон",
        subtitle: "systemctl suspend",
        glyph: "☽",
        words: &["suspend", "sleep", "ждущий", "уснуть"],
        action: || shell("systemctl suspend"),
        confirm: false,
    },
    Entry {
        title: "Гибернация",
        subtitle: "systemctl hibernate",
        glyph: "♄",
        words: &["hibernate", "спящий"],
        action: || shell("systemctl hibernate"),
        confirm: true,
    },
    Entry {
        title: "Перезагрузить",
        subtitle: "systemctl reboot",
        glyph: "☉",
        words: &["reboot", "restart", "перезапуск", "рестарт"],
        action: || shell("systemctl reboot"),
        confirm: true,
    },
    Entry {
        title: "Перезагрузить в прошивку",
        subtitle: "systemctl reboot --firmware-setup",
        glyph: "☉",
        words: &["bios", "uefi", "firmware", "биос"],
        action: || shell("systemctl reboot --firmware-setup"),
        confirm: true,
    },
    Entry {
        title: "Выключить",
        subtitle: "systemctl poweroff",
        glyph: "🜃",
        words: &["shutdown", "poweroff", "power off", "выключение"],
        action: || shell("systemctl poweroff"),
        confirm: true,
    },
    Entry {
        title: "Выйти из сеанса",
        subtitle: "Закрыть Alchemist",
        glyph: "🜁",
        words: &["logout", "log out", "exit", "quit", "выход"],
        action: || alchemist_or("quit", "loginctl terminate-session self"),
        confirm: true,
    },
];

pub struct Power;

impl Provider for Power {
    fn name(&self) -> &'static str {
        "power"
    }

    fn query(&mut self, query: &str, _exclusive: bool, out: &mut Vec<Item>) {
        let query = query.trim();
        if query.chars().count() < 2 {
            return;
        }
        for e in ENTRIES {
            let s = e
                .words
                .iter()
                .map(|w| score(query, w) * 0.9)
                .fold(score(query, e.title), f64::max);
            if s < 0.5 {
                continue;
            }
            let mut item = Item::new(e.title, "система", (e.action)())
                .subtitle(e.subtitle)
                .icon(Icon::Glyph(e.glyph.into()))
                .score(s * 0.95)
                .key(format!("power:{}", e.title));
            if e.confirm {
                item = item.confirm();
            }
            out.push(item);
        }
    }
}
