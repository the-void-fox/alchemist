//! Курсор прячется, пока печатают, и когда мышь давно стоит (`[input]
//! hide-cursor-typing`, `hide-cursor-after`). Шевельнули мышь — виден снова.
//! Прячется только картинка: окно под ним остаётся под ним.

use std::time::{Duration, Instant};

use smithay::reexports::calloop::timer::{TimeoutAction, Timer};

use tracing::{debug, warn};

use crate::{config::InputConfig, state::Alchemist};

#[derive(Debug)]
pub struct Hiding {
    typing: bool,
    /// Ноль — не прятать.
    after: Duration,
    hidden: bool,
    /// Когда мышь трогали в последний раз.
    moved: Instant,
    /// Таймер стоит. Когда курсор спрятан, его нет: просыпаться незачем.
    armed: bool,
}

/// Что делать таймеру.
#[derive(Debug, PartialEq)]
enum Tick {
    /// Рано: ещё столько.
    Wait(Duration),
    /// Больше не нужен; `true` — курсор сейчас спрятался.
    Done(bool),
}

impl Hiding {
    pub fn new(config: &InputConfig) -> Self {
        Self {
            typing: config.hide_cursor_typing,
            after: after(config),
            hidden: false,
            moved: Instant::now(),
            armed: false,
        }
    }

    /// Мышь трогали. `true` — курсор снова виден.
    fn moved(&mut self, now: Instant) -> bool {
        self.moved = now;
        std::mem::take(&mut self.hidden)
    }

    /// Нажали букву. `true` — курсор спрятался.
    fn typed(&mut self) -> bool {
        self.typing && !std::mem::replace(&mut self.hidden, true)
    }

    /// Через сколько завести таймер; `None` — не нужен или уже стоит.
    fn arm(&mut self) -> Option<Duration> {
        if self.armed || self.hidden || self.after.is_zero() {
            return None;
        }
        self.armed = true;
        Some(self.after)
    }

    /// Сработал таймер; `busy` — кнопку держат, что-то тащат.
    fn tick(&mut self, now: Instant, busy: bool) -> Tick {
        if self.hidden || self.after.is_zero() {
            self.armed = false;
            return Tick::Done(false);
        }
        if busy {
            return Tick::Wait(self.after);
        }
        let left = (self.moved + self.after).saturating_duration_since(now);
        if !left.is_zero() {
            return Tick::Wait(left);
        }
        self.armed = false;
        self.hidden = true;
        Tick::Done(true)
    }
}

fn after(config: &InputConfig) -> Duration {
    Duration::from_secs(config.hide_cursor_after.into())
}

impl Alchemist {
    pub fn cursor_hidden(&self) -> bool {
        self.hiding.hidden
    }

    /// Мышь двигали, жали или крутили.
    pub fn show_cursor(&mut self) {
        if self.hiding.moved(Instant::now()) {
            debug!("курсор снова виден");
            self.queue_redraw();
        }
        self.arm_hiding();
    }

    /// Программе ушла буква.
    pub fn cursor_typed(&mut self) {
        if self.hiding.typed() {
            debug!("курсор спрятан: печатают");
            self.queue_redraw();
        }
    }

    /// Новые настройки: курсор показать и отсчёт начать заново.
    pub fn cursor_config(&mut self, config: &InputConfig) {
        let hiding = &mut self.hiding;
        if (hiding.typing, hiding.after) == (config.hide_cursor_typing, after(config)) {
            return;
        }
        hiding.typing = config.hide_cursor_typing;
        hiding.after = after(config);
        self.show_cursor();
    }

    fn arm_hiding(&mut self) {
        let Some(first) = self.hiding.arm() else {
            return;
        };
        let timer = Timer::from_duration(first);
        let added = self.loop_handle.insert_source(timer, |_, _, state| {
            let busy = state.seat.get_pointer().is_some_and(|p| p.is_grabbed());
            match state.hiding.tick(Instant::now(), busy) {
                Tick::Wait(left) => TimeoutAction::ToDuration(left),
                Tick::Done(hid) => {
                    if hid {
                        debug!("курсор спрятан: мышь стоит");
                        state.queue_redraw();
                    }
                    TimeoutAction::Drop
                }
            }
        });
        if let Err(e) = added {
            self.hiding.armed = false;
            warn!("курсор: таймер не запущен: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hiding(typing: bool, after: u32) -> Hiding {
        Hiding::new(&InputConfig {
            hide_cursor_typing: typing,
            hide_cursor_after: after,
            ..InputConfig::default()
        })
    }

    #[test]
    fn off_by_default() {
        let mut h = Hiding::new(&InputConfig::default());
        assert!(!h.typed() && !h.hidden);
        assert_eq!(h.arm(), None);
    }

    #[test]
    fn typing_hides_and_the_mouse_shows() {
        let mut h = hiding(true, 0);
        assert!(h.typed(), "спрятался");
        assert!(!h.typed(), "уже спрятан: рисовать нечего");
        assert!(h.moved(Instant::now()), "показался");
        assert!(!h.moved(Instant::now()));
    }

    #[test]
    fn idle_mouse_hides_once_and_the_timer_stops() {
        let start = Instant::now();
        let second = Duration::from_secs(1);
        let mut h = hiding(false, 3);
        h.moved(start);
        assert_eq!(h.arm(), Some(second * 3));
        assert_eq!(h.arm(), None, "таймер один");
        h.moved(start + second);
        assert_eq!(h.tick(start + second * 3, false), Tick::Wait(second));
        assert_eq!(h.tick(start + second * 4, true), Tick::Wait(second * 3));
        assert_eq!(h.tick(start + second * 7, false), Tick::Done(true));
        assert!(h.hidden);
        assert_eq!(h.arm(), None, "спрятан — таймера нет");
        assert!(h.moved(start + second * 8));
        assert!(h.arm().is_some(), "показался — снова отсчёт");
        // Спрятался от печати раньше таймера: таймеру делать нечего.
        h.typing = true;
        h.typed();
        assert_eq!(h.tick(start + second * 9, false), Tick::Done(false));
    }
}
