//! Бездействие: через сколько без мыши и клавиатуры заблокировать сеанс,
//! погасить мониторы и усыпить компьютер. Видео и звонки могут это запретить (idle-inhibit),
//! тогда время не идёт — это ядро считает само (`Core::idle_for`). Внешний
//! swayidle тоже работает: ядро сообщает ему о вводе через ext-idle-notify.
//!
//! Действие `lock` — запустить блокировщик сейчас.

use std::time::Duration;

use alchemist_api::{Core, Extension, Knob, Plugin, Settings};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};

pub static PLUGIN: Plugin = Plugin::new("idle", "Блокировка, мониторы и сон по бездействию")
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
    Knob::number(
        "suspend",
        "Сон",
        "Через сколько; 0 — никогда",
        (0.0, 10800.0, 60.0),
        "с",
    ),
    Knob::toggle(
        "suspend-lock",
        "Не засыпать незапертым",
        "Для сна по бездействию: сначала запереть; не вышло — не спать",
    ),
    Knob::text(
        "suspend-command",
        "Чем усыплять",
        "Команда; применить — Enter",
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
    /// Секунды до сна; 0 — не засыпать.
    suspend: u64,
    /// Перед этим сном заблокировать.
    suspend_lock: bool,
    /// Чем усыплять (через sh -c).
    suspend_command: String,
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
            suspend: 0,
            suspend_lock: true,
            suspend_command: "systemctl suspend".into(),
            lock_command: "mercurius lock".into(),
        }
    }
}

fn new(settings: &Settings) -> Result<Box<dyn Extension>, String> {
    Ok(Box::new(Idle::new(settings.parse()?)))
}

struct Idle {
    config: Config,
    /// Уже заблокировали и погасили за это бездействие.
    locked: bool,
    off: bool,
    suspended: bool,
    /// Таймер заведён, и который он по счёту: прежние молчат.
    armed: bool,
    round: u64,
    /// Ждём, пока запрётся, чтобы уснуть: сколько ещё проверок.
    falling: Option<u32>,
}

/// Таймер проверки «уже заперто?» и сколько раз её повторять. Блокировщик
/// не поднялся — не засыпаем: компьютер проснулся бы открытым.
const FALLING: u64 = u64::MAX;
const CHECK: Duration = Duration::from_millis(250);
const CHECKS: u32 = 40;

/// Шаг бездействия: что сделать сейчас.
#[derive(Debug, Default, PartialEq)]
struct Due {
    lock: bool,
    off: bool,
    suspend: bool,
    /// Когда проверить снова.
    next: Option<Duration>,
}

impl Idle {
    fn new(config: Config) -> Self {
        Self {
            config,
            locked: false,
            off: false,
            suspended: false,
            armed: false,
            round: 0,
            falling: None,
        }
    }

    /// Что делать после `idle` бездействия.
    fn due(&self, idle: Duration) -> Due {
        let mut due = Due::default();
        for (seconds, done, now) in [
            (self.config.lock, self.locked, &mut due.lock),
            (self.config.screen_off, self.off, &mut due.off),
            (self.config.suspend, self.suspended, &mut due.suspend),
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
            self.round += 1;
            core.timer(next, self.round);
            self.armed = true;
        }
    }

    fn lock_now(&self, core: &mut dyn Core) {
        if !core.is_locked() {
            core.spawn(&self.config.lock_command);
        }
    }

    /// Пора спать: сразу или когда запрётся.
    fn fall_asleep(&mut self, core: &mut dyn Core) {
        if !self.config.suspend_lock || core.is_locked() {
            info!("бездействие: сон");
            core.spawn(&self.config.suspend_command);
            return;
        }
        self.lock_now(core);
        self.falling = Some(CHECKS);
        core.timer(CHECK, FALLING);
    }

    fn check_falling(&mut self, core: &mut dyn Core) {
        let Some(left) = self.falling.take() else {
            return;
        };
        if core.is_locked() {
            self.fall_asleep(core);
        } else if left > 1 {
            self.falling = Some(left - 1);
            core.timer(CHECK, FALLING);
        } else {
            warn!("бездействие: не заперлось, поэтому и не засыпаем");
        }
    }
}

impl Extension for Idle {
    fn configure(&mut self, settings: &Settings) -> Result<(), String> {
        self.config = settings.parse()?;
        // Срок мог стать ближе: таймер заведёт следующий ввод.
        self.armed = false;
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
        self.suspended = false;
        // Человек вернулся: сон отменяется.
        self.falling = None;
        self.arm(core);
    }

    fn timer(&mut self, token: u64, core: &mut dyn Core) {
        if token == FALLING {
            return self.check_falling(core);
        }
        if token != self.round {
            return;
        }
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
        if due.suspend {
            self.suspended = true;
            self.fall_asleep(core);
        }
        self.arm(core);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle(lock: u64, screen_off: u64) -> Idle {
        Idle::new(Config {
            lock,
            screen_off,
            ..Config::default()
        })
    }

    fn due(lock: bool, off: bool, next: Option<u64>) -> Due {
        Due {
            lock,
            off,
            suspend: false,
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
    fn sleep_is_a_step_of_its_own_and_off_by_default() {
        let mut i = idle(0, 600);
        assert_eq!(i.config.suspend, 0);
        i.config.suspend = 900;
        let s = Duration::from_secs;
        assert_eq!(i.due(s(600)), due(false, true, Some(300)));
        assert!(i.due(s(900)).suspend);
        i.suspended = true;
        assert!(
            !i.due(s(9000)).suspend,
            "проснулся сам — второй раз не спит"
        );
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
