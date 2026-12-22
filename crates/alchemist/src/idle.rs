//! Бездействие — механизм: когда человек в последний раз что-то делал,
//! погашены ли мониторы до первого ввода. Когда блокировать и гасить, решает
//! плагин idle; протоколы для программ — handlers/idle_protocol.rs.

use std::time::Instant;

use crate::state::Alchemist;

impl Alchemist {
    /// Ввод от человека: время бездействия — с нуля, мониторы — включить.
    pub fn activity(&mut self) {
        self.notify_activity();
        self.last_input = Instant::now();
        let woke = self.screen_off;
        if woke {
            self.screen_off = false;
            self.set_monitors_on(true);
        }
        self.ext_input(woke);
    }

    /// Погасить мониторы сейчас (действие screen-off, плагин idle). Любой
    /// ввод зажжёт.
    pub fn screen_off_now(&mut self) {
        self.screen_off = true;
        self.set_monitors_on(false);
    }
}
