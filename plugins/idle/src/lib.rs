//! Бездействие: через сколько без мыши и клавиатуры заблокировать сеанс и
//! погасить мониторы. Видео и звонки могут это запретить (idle-inhibit),
//! тогда время не идёт — это ядро считает само (`Core::idle_for`). Внешний
//! swayidle тоже работает: ядро сообщает ему о вводе через ext-idle-notify.
//!
//! Действие `lock` — запустить блокировщик сейчас.

use std::time::Duration;

use alchemist_api::{Core, Extension, Knob, Plugin, Settings};
use serde::{Deserialize, Serialize};
use tracing::info;

pub static PLUGIN: Plugin = Plugin::new("idle", "Блокировка и мониторы по бездействию")
    .with_extension(new)
    .with_actions(&["lock"])
    .with_knobs(KNOBS, || Settings::of(&Config::default()));

/// Что меняют в приложении настроек.
const KNOBS: &[Knob] = &[
    Knob::number(
        "lock",
        "Блокировка",
        "Через сколько; 0 — никогда",
        (0.0, 3600.0, 30.0),
        "с",
    ),
    Knob::number(
        "screen-off",
        "Погасить мониторы",
        "Через сколько; 0 — никогда",
        (0.0, 3600.0, 30.0),
        "с",
    ),
    Knob::text(
        "lock-command",
        "Чем блокировать",
        "Команда; применить — Enter",
    ),
];

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
struct Config {
    /// Секунды до блокировки; 0 — не блокировать.
    lock: u64,
    /// Секунды до того, как погаснут мониторы; 0 — не гасить.
    screen_off: u64,
    /// Чем блокировать (через sh -c). Программа должна уметь
    /// ext-session-lock: mercurius lock (по умолчанию), swaylock, hyprlock,
    /// gtklock.
    lock_command: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            lock: 0,
            screen_off: 600,
            lock_command: "mercurius lock".into(),
        }
    }
}

fn new(settings: &Settings) -> Result<Box<dyn Extension>, String> {
    Ok(Box::new(Idle {
        config: settings.parse()?,
        locked: false,
        off: false,
        armed: false,
    }))
}

struct Idle {
    config: Config,
    /// Уже заблокировали и погасили за это бездействие.
    locked: bool,
    off: bool,
    /// Таймер заведён.
    armed: bool,
}

/// Шаг бездействия: что сделать сейчас.
#[derive(Debug, Default, PartialEq)]
struct Due {
    lock: bool,
    off: bool,
    /// Когда проверить снова.
    next: Option<Duration>,
}

impl Idle {
    /// Что делать после `idle` бездействия.
    fn due(&self, idle: Duration) -> Due {
        let mut due = Due::default();
        for (seconds, done, now) in [
            (self.config.lock, self.locked, &mut due.lock),
            (self.config.screen_off, self.off, &mut due.off),
        ] {
            if seconds == 0 || done {
                continue;
            }
            let at = Duration::from_secs(seconds);
            if idle >= at {
                *now = true;
            } else {
                let left = at - idle;
                due.next = Some(due.next.map_or(left, |n: Duration| n.min(left)));
            }
        }
        due
    }

    /// Завести таймер до ближайшего шага.
    fn arm(&mut self, core: &mut dyn Core) {
        if self.armed {
            return;
        }
        if let Some(next) = self.due(core.idle_for()).next {
            core.timer(next, 0);
            self.armed = true;
        }
    }

    fn lock_now(&self, core: &mut dyn Core) {
        if !core.is_locked() {
            core.spawn(&self.config.lock_command);
        }
    }
}

impl Extension for Idle {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        self.config = settings.parse()?;
        Ok(())
    }

    fn action(&mut self, name: &str, _: &str, core: &mut dyn Core) {
        if name == "lock" {
            self.lock_now(core);
        }
    }

    fn started(&mut self, core: &mut dyn Core) {
        self.arm(core);
    }

    fn input(&mut self, core: &mut dyn Core) {
        self.locked = false;
        self.off = false;
        self.arm(core);
    }

    fn timer(&mut self, _: u64, core: &mut dyn Core) {
        self.armed = false;
        let due = self.due(core.idle_for());
        if due.lock {
            self.locked = true;
            if !core.is_locked() {
                info!("бездействие: блокировка");
                self.lock_now(core);
            }
        }
        if due.off {
            self.off = true;
            info!("бездействие: мониторы гаснут");
            core.screen_off();
        }
        self.arm(core);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle(lock: u64, screen_off: u64) -> Idle {
        Idle {
            config: Config {
                lock,
                screen_off,
                ..Config::default()
            },
            locked: false,
            off: false,
            armed: false,
        }
    }

    fn due(lock: bool, off: bool, next: Option<u64>) -> Due {
        Due {
            lock,
            off,
            next: next.map(Duration::from_secs),
        }
    }

    #[test]
    fn steps_come_in_order_and_once() {
        let mut i = idle(300, 600);
        let s = Duration::from_secs;
        assert_eq!(i.due(s(0)), due(false, false, Some(300)));
        assert_eq!(i.due(s(300)), due(true, false, Some(300)));
        i.locked = true;
        assert_eq!(i.due(s(450)), due(false, false, Some(150)));
        assert_eq!(i.due(s(600)), due(false, true, None));
        i.off = true;
        assert_eq!(i.due(s(9000)), due(false, false, None));
    }

    #[test]
    fn zero_means_never() {
        assert_eq!(
            idle(0, 0).due(Duration::from_secs(100_000)),
            due(false, false, None)
        );
        assert_eq!(
            idle(0, 60).due(Duration::from_secs(10)),
            due(false, false, Some(50))
        );
    }

    #[test]
    fn settings_are_checked() {
        let bad = Settings::new(toml::from_str("lock-comand = \"x\"").unwrap());
        assert!(new(&bad).is_err());
    }
}
