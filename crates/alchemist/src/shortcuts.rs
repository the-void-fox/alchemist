//! Сочетания в работе: нажали клавишу, кнопку мыши, крутнули колесо —
//! какие действия выполнить. Разбор конфига — в binds.rs.
//!
//! Сочетание берётся из текущего режима (`mode`). Под блокировкой работают
//! только `locked`. Программа в фокусе может попросить сочетания себе
//! (keyboard-shortcuts-inhibit: виртуальные машины, удалённый рабочий стол),
//! тогда работают только `allow-inhibit = false`. Ctrl+Alt+F1…F12 работают
//! всегда.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use smithay::{
    backend::input::{Axis, KeyState},
    input::keyboard::{FilterResult, Keycode, KeysymHandle, keysyms, xkb},
    reexports::calloop::{
        RegistrationToken,
        timer::{TimeoutAction, Timer},
    },
    wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorSeat,
};
use tracing::{info, warn};

use crate::{
    binds::{Action, Bind, Mods, Trigger, Wheel, modifier_key},
    state::Alchemist,
};

/// Что зажато сейчас и чего ждёт.
#[derive(Debug, Default)]
pub struct Held {
    /// Сочетания на отпускание: клавиша → действия.
    pub keys_on_release: HashMap<Keycode, Vec<Action>>,
    pub buttons_on_release: HashMap<u32, Vec<Action>>,
    /// Кнопки, чьё нажатие ушло в сочетание: их отпускание программе тоже
    /// не нужно.
    pub suppressed_buttons: HashSet<u32>,
    /// Модификатор нажат один: отпустят, ничего не нажав между, — это
    /// сочетание на него.
    pub tap: Option<(Keycode, Mods)>,
    /// Повтор зажатого сочетания: клавиша и таймер.
    pub repeat: Option<(Keycode, RegistrationToken)>,
    /// Задержка до повтора и повторов в секунду — как у букв (`[input]`).
    pub repeat_info: (i32, i32),
    /// Колесо, накопленное до щелчка (120), по осям: вертикаль, горизонталь.
    pub wheel: [f64; 2],
}

impl Alchemist {
    /// Сочетание, которое сработает на `trigger` с `mods` сейчас: из
    /// текущего режима; под блокировкой — только `locked`; программа
    /// забрала сочетания — только те, что ей не отдаются.
    pub fn find_bind(&self, trigger: Trigger, mods: Mods) -> Option<&Bind> {
        let locked = self.is_locked();
        let inhibited = self.shortcuts_inhibited();
        self.binds.active(self.mode.as_deref()).iter().find(|b| {
            b.trigger == trigger
                && b.mods == mods
                && (!locked || b.locked)
                && (!inhibited || !b.inhibitable)
        })
    }

    /// Модификаторы, зажатые сейчас.
    pub fn current_mods(&self) -> Mods {
        self.seat
            .get_keyboard()
            .map_or_else(Mods::default, |k| Mods::from(&k.modifier_state()))
    }

    /// Клавиша от клавиатуры: сочетание забирает её себе (`Intercept`) и
    /// кладёт действия в `todo`, иначе она идёт программе.
    pub fn filter_key(
        &mut self,
        keycode: Keycode,
        state: KeyState,
        mods: Mods,
        keysym: &KeysymHandle<'_>,
        todo: &mut Vec<Action>,
    ) -> FilterResult<()> {
        // Латинское значение клавиши: сочетания работают и в русской раскладке.
        let sym = keysym.raw_latin_sym_or_raw_current_sym();
        let pressed = state == KeyState::Pressed;
        // Ctrl+Alt+F1…F12: xkb сам превращает их в XF86Switch_VT_N.
        let modified = keysym.modified_sym().raw();
        if pressed
            && (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12).contains(&modified)
        {
            self.stop_repeat(None);
            self.suppressed.insert(keycode);
            let vt = (modified - keysyms::KEY_XF86Switch_VT_1 + 1) as i32;
            todo.push(Action::SwitchVt(vt));
            return FilterResult::Intercept(());
        }
        // Ввод взяло дополнение (обзор): клавиши — ему, кроме его же
        // сочетаний (Mod+Tab закрывает обзор, Alt+Tab листает дальше). Нажатые
        // при нём не отпускаются потом в окне, которое их не видело.
        if let Some(plugin) = self.input_grab() {
            self.stop_repeat(None);
            let own = |bind: &Bind| {
                bind.actions
                    .iter()
                    .all(|a| matches!(a, Action::Plugin { plugin: p, .. } if *p == plugin))
            };
            if pressed {
                self.suppressed.insert(keycode);
                self.held.tap = sym
                    .and_then(modifier_key)
                    .filter(|m| *m == mods)
                    .map(|m| (keycode, m));
                let bind = sym
                    .and_then(|sym| self.find_bind(Trigger::Key(sym), mods))
                    .filter(|b| own(b))
                    .cloned();
                if let Some(bind) = bind {
                    if bind.release {
                        self.held.keys_on_release.insert(keycode, bind.actions);
                    } else {
                        todo.extend(bind.actions);
                    }
                    return FilterResult::Intercept(());
                }
            } else {
                self.suppressed.remove(&keycode);
                if let Some(actions) = self.held.keys_on_release.remove(&keycode) {
                    todo.extend(actions);
                }
                if let Some((_, tap)) = self.held.tap.take_if(|(code, _)| *code == keycode)
                    && let Some(bind) = self
                        .find_bind(Trigger::Tap(tap), Mods::default())
                        .filter(|b| own(b))
                {
                    todo.extend(bind.actions.iter().cloned());
                }
            }
            let key = sym.unwrap_or_else(|| keysym.modified_sym());
            todo.push(Action::Grabbed {
                key: xkb::keysym_get_name(key),
                pressed,
                modifiers: mods,
            });
            return FilterResult::Intercept(());
        }
        if !pressed {
            self.stop_repeat(Some(keycode));
            if let Some(actions) = self.held.keys_on_release.remove(&keycode) {
                todo.extend(actions);
            }
            if let Some((_, tap)) = self.held.tap.take_if(|(code, _)| *code == keycode)
                && let Some(bind) = self.find_bind(Trigger::Tap(tap), Mods::default())
            {
                todo.extend(bind.actions.iter().cloned());
            }
            return if self.suppressed.remove(&keycode) {
                FilterResult::Intercept(())
            } else {
                FilterResult::Forward
            };
        }
        // Новая клавиша обрывает повтор прежней, как у букв.
        self.stop_repeat(None);
        // Модификатор нажат один — может, сочетание на него. Программе он
        // всё равно нужен: Super+буква у неё может быть своя.
        self.held.tap = sym
            .and_then(modifier_key)
            .filter(|m| *m == mods)
            .map(|m| (keycode, m));
        let Some(sym) = sym else {
            return FilterResult::Forward;
        };
        if let Some(bind) = self.find_bind(Trigger::Key(sym), mods).cloned() {
            if bind.release {
                self.held.keys_on_release.insert(keycode, bind.actions);
            } else {
                if bind.repeat {
                    self.start_repeat(keycode, bind.actions.clone(), bind.locked);
                }
                todo.extend(bind.actions);
            }
            if bind.pass {
                return FilterResult::Forward;
            }
            self.suppressed.insert(keycode);
            return FilterResult::Intercept(());
        }
        // Не сочетание: может, клавиша нужна дополнению (Esc прячет
        // спецстол). Пока клавиатуру держит лаунчер — ему; под блокировкой
        // и у программы, забравшей сочетания, — им.
        if self.exclusive_layer.is_none() && !self.is_locked() && !self.shortcuts_inhibited() {
            let name = xkb::keysym_get_name(sym);
            let modifiers = mods != Mods::default();
            if let Some(action) = self.ext_key(&name, modifiers) {
                self.suppressed.insert(keycode);
                todo.push(action);
                return FilterResult::Intercept(());
            }
        }
        FilterResult::Forward
    }

    /// Повторять `actions`, пока зажата `keycode`: с задержкой и частотой
    /// повтора букв.
    fn start_repeat(&mut self, keycode: Keycode, actions: Vec<Action>, locked: bool) {
        let (delay, rate) = self.held.repeat_info;
        if rate <= 0 {
            return;
        }
        let every = Duration::from_secs_f64(1.0 / f64::from(rate));
        let timer = Timer::from_duration(Duration::from_millis(delay.max(0) as u64));
        let added = self.loop_handle.insert_source(timer, move |_, _, state| {
            // Отпускание потерялось или экран заблокировали — хватит.
            let held = state
                .seat
                .get_keyboard()
                .is_some_and(|k| k.pressed_keys().contains(&keycode));
            if !held || (state.is_locked() && !locked) {
                state.held.repeat = None;
                return TimeoutAction::Drop;
            }
            for action in actions.clone() {
                state.run(action);
            }
            TimeoutAction::ToDuration(every)
        });
        match added {
            Ok(token) => self.held.repeat = Some((keycode, token)),
            Err(e) => warn!("повтор сочетания не запущен: {e}"),
        }
    }

    /// Остановить повтор: клавиши `keycode` или любой (`None`).
    pub fn stop_repeat(&mut self, keycode: Option<Keycode>) {
        if let Some((code, token)) = self.held.repeat
            && keycode.is_none_or(|k| k == code)
        {
            self.loop_handle.remove(token);
            self.held.repeat = None;
        }
    }

    /// Кнопка мыши — сочетание? `true` — забрана, программе и окну её не
    /// видеть. Пока окно тащат, сочетаний с кнопками нет.
    pub fn button_bind(&mut self, button: u32, pressed: bool, grabbed: bool) -> bool {
        if !pressed {
            if let Some(actions) = self.held.buttons_on_release.remove(&button) {
                self.run_all(actions);
            }
            return self.held.suppressed_buttons.remove(&button);
        }
        self.held.tap = None;
        if grabbed {
            return false;
        }
        let Some(bind) = self
            .find_bind(Trigger::Button(button), self.current_mods())
            .cloned()
        else {
            return false;
        };
        if bind.release {
            self.held.buttons_on_release.insert(button, bind.actions);
        } else {
            self.run_all(bind.actions);
        }
        if bind.pass {
            return false;
        }
        self.held.suppressed_buttons.insert(button);
        true
    }

    /// Колесо мыши: `v120` — сдвиг, 120 — один щелчок. Сочетание
    /// срабатывает на каждый полный щелчок. `true` — прокрутку забрали.
    pub fn wheel_bind(&mut self, axis: Axis, v120: f64) -> bool {
        if v120 == 0.0 {
            return false;
        }
        self.held.tap = None;
        if self.seat.get_pointer().is_some_and(|p| p.is_grabbed()) {
            return false;
        }
        let (i, back, forth) = match axis {
            Axis::Vertical => (0, Wheel::Up, Wheel::Down),
            Axis::Horizontal => (1, Wheel::Left, Wheel::Right),
        };
        let wheel = if v120 > 0.0 { forth } else { back };
        let Some(bind) = self
            .find_bind(Trigger::Wheel(wheel), self.current_mods())
            .cloned()
        else {
            self.held.wheel[i] = 0.0;
            return false;
        };
        let sum = &mut self.held.wheel[i];
        // Повернули в другую сторону — считать заново.
        if *sum * v120 < 0.0 {
            *sum = 0.0;
        }
        *sum += v120;
        let mut steps = 0;
        while sum.abs() >= 120.0 {
            *sum -= 120f64.copysign(*sum);
            steps += 1;
        }
        for _ in 0..steps {
            self.run_all(bind.actions.clone());
        }
        !bind.pass
    }

    pub fn run_all(&mut self, actions: Vec<Action>) {
        for action in actions {
            self.run(action);
        }
    }

    /// Клавиша, когда ввод у дополнения.
    pub fn grabbed_key(&mut self, key: &str, pressed: bool, modifiers: Mods) {
        self.ext_grabbed(&alchemist_api::Input::Key {
            name: key,
            pressed,
            modifiers: modifiers.into(),
        });
    }

    /// Сменить режим клавиш.
    pub fn set_mode(&mut self, mode: Option<String>) {
        if mode == self.mode {
            return;
        }
        info!("режим клавиш: {}", mode.as_deref().unwrap_or("обычный"));
        self.mode = mode;
    }

    /// Программа в фокусе забрала сочетания себе.
    pub fn shortcuts_inhibited(&self) -> bool {
        self.seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .and_then(|surface| self.seat.keyboard_shortcuts_inhibitor_for_surface(&surface))
            .is_some_and(|inhibitor| inhibitor.is_active())
    }

    /// Вернуть сочетания себе у программы в фокусе или снова отдать ей.
    pub fn toggle_shortcuts_inhibit(&mut self) {
        let inhibitor = self
            .seat
            .get_keyboard()
            .and_then(|k| k.current_focus())
            .and_then(|surface| self.seat.keyboard_shortcuts_inhibitor_for_surface(&surface));
        match inhibitor {
            None => info!("программа в фокусе сочетаний себе не просила"),
            Some(inhibitor) if inhibitor.is_active() => {
                inhibitor.inactivate();
                info!("сочетания снова работают у программы в фокусе");
            }
            Some(inhibitor) => {
                inhibitor.activate();
                info!("сочетания отданы программе в фокусе");
            }
        }
    }
}
