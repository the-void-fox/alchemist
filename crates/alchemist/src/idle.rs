//! Бездействие: через сколько без мыши и клавиатуры заблокировать сеанс и
//! погасить мониторы. Видео и звонки могут это запретить (idle-inhibit),
//! тогда время не идёт. Внешний swayidle тоже работает — через
//! ext-idle-notify; ему ядро только сообщает о вводе.

use std::time::{Duration, Instant};

use serde::Deserialize;
use smithay::reexports::calloop::{
    RegistrationToken,
    timer::{TimeoutAction, Timer},
};
use tracing::{info, warn};

use crate::state::Alchemist;

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct IdleConfig {
    /// Секунды до блокировки; 0 — не блокировать.
    pub lock: u64,
    /// Секунды до того, как погаснут мониторы; 0 — не гасить.
    pub screen_off: u64,
    /// Чем блокировать (через sh -c). Программа должна уметь
    /// ext-session-lock: swaylock, hyprlock, gtklock.
    pub lock_command: String,
}

impl Default for IdleConfig {
    fn default() -> Self {
        Self {
            lock: 0,
            screen_off: 600,
            lock_command: "swaylock -f".into(),
        }
    }
}

/// Что уже случилось с начала бездействия.
pub struct Idle {
    pub config: IdleConfig,
    /// Последний ввод от человека (или запуск, или конец видео).
    last_input: Instant,
    locked: bool,
    screen_off: bool,
    timer: Option<RegistrationToken>,
}

impl Idle {
    pub fn new(config: IdleConfig) -> Self {
        Self {
            config,
            last_input: Instant::now(),
            locked: false,
            screen_off: false,
            timer: None,
        }
    }

    /// Начать отсчёт бездействия заново, не трогая мониторы.
    pub fn touch(&mut self) {
        self.last_input = Instant::now();
    }

    /// Что делать после `idle` бездействия и когда проверить снова.
    fn due(&self, idle: Duration) -> (bool, bool, Option<Duration>) {
        let steps = [
            (self.config.lock, self.locked),
            (self.config.screen_off, self.screen_off),
        ];
        let mut now = [false; 2];
        let mut next: Option<Duration> = None;
        for (i, (seconds, done)) in steps.into_iter().enumerate() {
            if seconds == 0 || done {
                continue;
            }
            let at = Duration::from_secs(seconds);
            if idle >= at {
                now[i] = true;
            } else {
                let left = at - idle;
                next = Some(next.map_or(left, |n| n.min(left)));
            }
        }
        (now[0], now[1], next)
    }
}

impl Alchemist {
    /// Ввод от человека: время бездействия — с нуля, мониторы — включить.
    pub fn activity(&mut self) {
        let seat = self.seat.clone();
        self.idle_notifier_state.notify_activity(&seat);
        self.idle.touch();
        if self.idle.screen_off {
            self.set_monitors_on(true);
        }
        self.idle.locked = false;
        self.idle.screen_off = false;
        if self.idle.timer.is_none() {
            self.arm_idle_timer();
        }
    }

    /// Завести таймер до ближайшего шага.
    pub fn arm_idle_timer(&mut self) {
        let (_, _, next) = self.idle.due(self.idle.last_input.elapsed());
        let Some(next) = next else {
            return;
        };
        let token = self
            .loop_handle
            .insert_source(Timer::from_duration(next), |_, _, state| state.idle_tick());
        match token {
            Ok(token) => self.idle.timer = Some(token),
            Err(e) => warn!("таймер бездействия: {e}"),
        }
    }

    fn idle_tick(&mut self) -> TimeoutAction {
        // Программа просит не засыпать: считаем, что человек здесь.
        if self.idle_inhibited() {
            self.idle.touch();
        }
        let (lock, off, next) = self.idle.due(self.idle.last_input.elapsed());
        if lock {
            self.idle.locked = true;
            if !self.is_locked() {
                info!("бездействие: блокировка");
                self.lock_now();
            }
        }
        if off {
            self.idle.screen_off = true;
            info!("бездействие: мониторы гаснут");
            self.set_monitors_on(false);
        }
        match next {
            Some(next) => TimeoutAction::ToDuration(next),
            None => {
                self.idle.timer = None;
                TimeoutAction::Drop
            }
        }
    }

    /// Запустить программу блокировки из [idle] lock-command.
    pub fn lock_now(&mut self) {
        if self.is_locked() {
            return;
        }
        let mut process = std::process::Command::new("sh");
        process.arg("-c").arg(&self.idle.config.lock_command);
        self.spawn(process);
    }

    /// Погасить мониторы сейчас (действие screen-off). Любой ввод зажжёт.
    pub fn screen_off_now(&mut self) {
        self.idle.screen_off = true;
        self.set_monitors_on(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idle(lock: u64, screen_off: u64) -> Idle {
        Idle::new(IdleConfig {
            lock,
            screen_off,
            ..IdleConfig::default()
        })
    }

    #[test]
    fn steps_come_in_order_and_once() {
        let mut i = idle(300, 600);
        let s = Duration::from_secs;
        assert_eq!(i.due(s(0)), (false, false, Some(s(300))));
        assert_eq!(i.due(s(300)), (true, false, Some(s(300))));
        i.locked = true;
        assert_eq!(i.due(s(450)), (false, false, Some(s(150))));
        assert_eq!(i.due(s(600)), (false, true, None));
        i.screen_off = true;
        assert_eq!(i.due(s(9000)), (false, false, None));
    }

    #[test]
    fn zero_means_never() {
        let i = idle(0, 0);
        assert_eq!(i.due(Duration::from_secs(100_000)), (false, false, None));
        let i = idle(0, 60);
        assert_eq!(
            i.due(Duration::from_secs(10)),
            (false, false, Some(Duration::from_secs(50)))
        );
    }
}
