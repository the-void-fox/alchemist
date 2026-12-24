//! Ввод из скриптов: `alchemist msg pointer|key|type` водит мышью и
//! нажимает клавиши, как устройство. Для автоматических проверок; cargo-фича
//! `script-input`, и в конфиге — только с `[ipc] input = true`.

use anyhow::{Context, Result, bail};
use smithay::{
    backend::input::{Axis, AxisSource, ButtonState, KeyState},
    input::{
        keyboard::{Keycode, Keysym, keysyms, xkb},
        pointer::AxisFrame,
    },
    utils::{Clock, Monotonic, Point},
};

use crate::{
    ipc::{Pointer, Request},
    state::Alchemist,
};

impl Alchemist {
    /// Запрос мыши или клавиатуры из IPC; `[ipc] input` уже проверен.
    pub fn script_input(&mut self, request: Request) -> Result<()> {
        match request {
            Request::Pointer(pointer) => {
                self.ipc_pointer(pointer)?;
            }
            Request::Key(combos) => {
                let combos = combos
                    .iter()
                    .map(|c| self.combo_keys(c))
                    .collect::<Result<Vec<_>>>()?;
                self.activity();
                for keys in combos {
                    self.tap_keys(&keys);
                }
            }
            Request::Hold { combo, down } => {
                let keys = self.combo_keys(&combo)?;
                self.activity();
                self.hold_keys(&keys, down);
            }
            Request::Type(text) => {
                // Сначала найти все клавиши: не напечатать половину.
                let keys = text
                    .chars()
                    .map(|ch| self.char_keys(ch))
                    .collect::<Result<Vec<_>>>()?;
                self.activity();
                for keys in keys {
                    self.tap_keys(&keys);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn ipc_pointer(&mut self, request: Pointer) -> Result<()> {
        // Время — по тем же часам, что у libinput.
        let time = Clock::<Monotonic>::new().now().as_millis();
        self.activity();
        match request {
            Pointer::Move { x, y } => {
                if self.monitors.at(x, y).is_none() {
                    bail!("точка {x}, {y} — не на мониторе");
                }
                let location = Point::from((x, y));
                self.pointer_to(location, time);
                self.hover(location);
            }
            Pointer::Press(button) => self.on_button(button.code(), ButtonState::Pressed, time),
            Pointer::Release(button) => {
                self.on_button(button.code(), ButtonState::Released, time);
            }
            Pointer::Click(button) => {
                self.on_button(button.code(), ButtonState::Pressed, time);
                self.on_button(button.code(), ButtonState::Released, time);
            }
            Pointer::Scroll(steps) => {
                self.show_cursor();
                if self.input_grab().is_some() {
                    self.grabbed_scroll(0.0, steps);
                    return Ok(());
                }
                if self.wheel_bind(Axis::Vertical, steps * 120.0) {
                    return Ok(());
                }
                let frame = AxisFrame::new(time)
                    .source(AxisSource::Wheel)
                    .value(Axis::Vertical, steps * 15.0)
                    .v120(Axis::Vertical, (steps * 120.0).round() as i32);
                let pointer = self.seat.get_pointer().unwrap();
                pointer.axis(self, frame);
                pointer.frame(self);
            }
        }
        Ok(())
    }

    /// Клавиша, которая в текущей раскладке даёт `sym`, и нужен ли к ней
    /// Shift.
    fn key_for(&mut self, sym: Keysym) -> Option<(Keycode, bool)> {
        let keyboard = self.seat.get_keyboard().unwrap();
        keyboard.with_xkb_state(self, |context| {
            let xkb = context.xkb().lock().unwrap();
            let layout = xkb.active_layout().0;
            // SAFETY: раскладкой пользуемся, только пока держим замок Xkb, и
            // никуда её не уносим.
            let keymap = unsafe { xkb.keymap() };
            let mut found = None;
            keymap.key_for_each(|keymap, code| {
                if found.is_some() {
                    return;
                }
                // Уровни 0 и 1 — без Shift и с ним; AltGr не трогаем.
                let levels = keymap.num_levels_for_key(code, layout).min(2);
                for level in 0..levels {
                    if keymap
                        .key_get_syms_by_level(code, layout, level)
                        .contains(&sym)
                    {
                        found = Some((code, level == 1));
                        return;
                    }
                }
            });
            found
        })
    }

    /// Клавиши сочетания вроде «ctrl+shift+Tab»: модификаторы, потом сама
    /// клавиша.
    fn combo_keys(&mut self, combo: &str) -> anyhow::Result<Vec<Keycode>> {
        let mut parts: Vec<&str> = combo.split('+').collect();
        // «ctrl++» — плюс.
        if combo.ends_with("++") {
            parts.truncate(parts.len() - 2);
            parts.push("plus");
        }
        let (name, mods) = parts.split_last().context("пустое сочетание")?;
        let modifier = |m: &str| match m.to_lowercase().as_str() {
            "ctrl" | "control" => Some(keysyms::KEY_Control_L),
            "shift" => Some(keysyms::KEY_Shift_L),
            "alt" => Some(keysyms::KEY_Alt_L),
            "super" | "logo" | "mod4" => Some(keysyms::KEY_Super_L),
            _ => None,
        };
        let mut keys = Vec::new();
        for m in mods {
            let sym = modifier(m)
                .with_context(|| format!("модификатора «{m}» нет: ctrl, shift, alt, super"))?;
            let (code, _) = self
                .key_for(Keysym::new(sym))
                .with_context(|| format!("нет клавиши {m} в раскладке"))?;
            keys.push(code);
        }
        // Один модификатор — тоже клавиша: key --hold alt.
        if let Some(sym) = modifier(name) {
            let (code, _) = self
                .key_for(Keysym::new(sym))
                .with_context(|| format!("нет клавиши {name} в раскладке"))?;
            keys.push(code);
            return Ok(keys);
        }
        let sym = [xkb::KEYSYM_NO_FLAGS, xkb::KEYSYM_CASE_INSENSITIVE]
            .into_iter()
            .map(|flags| xkb::keysym_from_name(name, flags))
            .find(|s| s.raw() != keysyms::KEY_NoSymbol)
            .or_else(|| {
                let mut chars = name.chars();
                let ch = chars.next()?;
                chars
                    .next()
                    .is_none()
                    .then(|| xkb::utf32_to_keysym(ch as u32))
            })
            .with_context(|| format!("клавиши «{name}» нет"))?;
        let (code, shift) = self
            .key_for(sym)
            .with_context(|| format!("«{name}» нет в текущей раскладке"))?;
        if shift {
            keys.push(self.key_for(Keysym::new(keysyms::KEY_Shift_L)).unwrap().0);
        }
        keys.push(code);
        Ok(keys)
    }

    /// Клавиши для символа: с Shift, если он нужен.
    fn char_keys(&mut self, ch: char) -> anyhow::Result<Vec<Keycode>> {
        let sym = match ch {
            '\n' => Keysym::new(keysyms::KEY_Return),
            '\t' => Keysym::new(keysyms::KEY_Tab),
            ch => xkb::utf32_to_keysym(ch as u32),
        };
        let (code, shift) = self
            .key_for(sym)
            .with_context(|| format!("«{ch}» нет в текущей раскладке"))?;
        let mut keys = Vec::new();
        if shift {
            keys.extend(self.key_for(Keysym::new(keysyms::KEY_Shift_L)).map(|k| k.0));
        }
        keys.push(code);
        Ok(keys)
    }

    /// Зажать клавиши по порядку (`down`) или отпустить в обратном.
    fn hold_keys(&mut self, keys: &[Keycode], down: bool) {
        let time = smithay::utils::Clock::<smithay::utils::Monotonic>::new()
            .now()
            .as_millis();
        if down {
            for &key in keys {
                self.on_key(key, KeyState::Pressed, time);
            }
        } else {
            for &key in keys.iter().rev() {
                self.on_key(key, KeyState::Released, time);
            }
        }
    }

    /// Нажать клавиши по порядку и отпустить в обратном — как человек
    /// нажимает сочетание.
    fn tap_keys(&mut self, keys: &[Keycode]) {
        let time = smithay::utils::Clock::<smithay::utils::Monotonic>::new()
            .now()
            .as_millis();
        for &key in keys {
            self.on_key(key, KeyState::Pressed, time);
        }
        for &key in keys.iter().rev() {
            self.on_key(key, KeyState::Released, time);
        }
    }
}
