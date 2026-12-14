//! Клавиатура и мышь.

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    input::{
        keyboard::{FilterResult, Keycode, Keysym, keysyms, xkb},
        pointer::{
            AxisFrame, ButtonEvent, CursorIcon, CursorImageStatus, Focus, GrabStartData,
            MotionEvent,
        },
    },
    utils::{Logical, Point, SERIAL_COUNTER, Serial},
};
use tracing::debug;

use anyhow::Context;

use crate::{
    binds::{Action, Mods},
    grabs::{Drag, WindowGrab},
    place::Edges,
    state::Alchemist,
};

/// Левая кнопка мыши (linux/input-event-codes.h).
pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;

impl Alchemist {
    pub fn process_input_event<I: InputBackend>(&mut self, event: InputEvent<I>) {
        // Отпущенная клавиша или кнопка не будит: иначе screen-off по
        // сочетанию тут же зажёг бы мониторы обратно.
        let wakes = match &event {
            InputEvent::DeviceAdded { .. } | InputEvent::DeviceRemoved { .. } => false,
            InputEvent::Keyboard { event } => event.state() == KeyState::Pressed,
            InputEvent::PointerButton { event } => event.state() == ButtonState::Pressed,
            _ => true,
        };
        if wakes {
            self.activity();
        }
        match event {
            InputEvent::Keyboard { event } => {
                self.on_key(event.key_code(), event.state(), Event::time_msec(&event));
            }
            // Мышь и тачпад: смещение.
            InputEvent::PointerMotion { event } => {
                self.on_relative_motion(
                    event.delta(),
                    event.delta_unaccel(),
                    event.time(),
                    event.time_msec(),
                );
            }
            // Планшет, окно вложенного режима: точка на мониторе.
            InputEvent::PointerMotionAbsolute { event } => {
                let Some(a) = self.monitors.focused().map(|m| m.area) else {
                    return;
                };
                let location = event.position_transformed((a.w, a.h).into())
                    + Point::from((a.x as f64, a.y as f64));
                self.pointer_to(location, event.time_msec());
                self.hover(location);
            }
            InputEvent::PointerButton { event } => {
                self.on_button(event.button_code(), event.state(), event.time_msec());
            }
            InputEvent::PointerAxis { event } => {
                let source = event.source();
                let amount = |axis| {
                    event
                        .amount(axis)
                        .unwrap_or_else(|| event.amount_v120(axis).unwrap_or(0.0) * 15.0 / 120.0)
                };
                let mut frame = AxisFrame::new(event.time_msec()).source(source);
                for axis in [Axis::Horizontal, Axis::Vertical] {
                    let value = amount(axis);
                    if value != 0.0 {
                        frame = frame.value(axis, value);
                        if let Some(discrete) = event.amount_v120(axis) {
                            frame = frame.v120(axis, discrete as i32);
                        }
                    }
                    // Палец убрали с тачпада: прокрутка закончилась.
                    if source == AxisSource::Finger && event.amount(axis) == Some(0.0) {
                        frame = frame.stop(axis);
                    }
                }
                let pointer = self.seat.get_pointer().unwrap();
                pointer.axis(self, frame);
                pointer.frame(self);
            }
            _ => {}
        }
    }

    /// Кнопка мыши: от устройства или от скрипта (IPC).
    pub fn on_button(&mut self, button: u32, state: ButtonState, time: u32) {
        let serial = SERIAL_COUNTER.next_serial();
        let pointer = self.seat.get_pointer().unwrap();
        if state == ButtonState::Pressed && !pointer.is_grabbed() {
            self.on_press(button, serial);
        }
        pointer.button(
            self,
            &ButtonEvent {
                button,
                state,
                serial,
                time,
            },
        );
        pointer.frame(self);
    }

    /// Курсор — в точку `location`; фокус от этого не меняется.
    pub fn pointer_to(&mut self, location: Point<f64, Logical>, time: u32) {
        let pointer = self.seat.get_pointer().unwrap();
        let under = self.surface_under(location);
        let motion = MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time,
        };
        pointer.motion(self, under, &motion);
        pointer.frame(self);
        if !pointer.is_grabbed() {
            self.edge_cursor(location);
        }
        // Курсор рисуем сами.
        self.queue_redraw();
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
    pub fn combo_keys(&mut self, combo: &str) -> anyhow::Result<Vec<Keycode>> {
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
    pub fn char_keys(&mut self, ch: char) -> anyhow::Result<Vec<Keycode>> {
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
    pub fn hold_keys(&mut self, keys: &[Keycode], down: bool) {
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
    pub fn tap_keys(&mut self, keys: &[Keycode]) {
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

    pub fn on_key(&mut self, keycode: Keycode, state: KeyState, time: u32) {
        let keyboard = self.seat.get_keyboard().unwrap();
        let serial = SERIAL_COUNTER.next_serial();
        let action = keyboard.input(self, keycode, state, serial, time, |data, mods, keysym| {
            if state == KeyState::Released {
                return if data.suppressed.remove(&keycode) {
                    FilterResult::Intercept(None)
                } else {
                    FilterResult::Forward
                };
            }
            // Ctrl+Alt+F1…F12: xkb сам превращает их в XF86Switch_VT_N.
            let modified = keysym.modified_sym().raw();
            if (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12).contains(&modified) {
                data.suppressed.insert(keycode);
                let vt = (modified - keysyms::KEY_XF86Switch_VT_1 + 1) as i32;
                return FilterResult::Intercept(Some(Action::SwitchVt(vt)));
            }
            // Под блокировкой сочетаний нет: всё — блокировщику.
            if data.is_locked() {
                return FilterResult::Forward;
            }
            // Латинское значение клавиши: сочетания работают и в русской раскладке.
            let sym = keysym.raw_latin_sym_or_raw_current_sym();
            let mods = Mods::from(mods);
            if let Some(bind) = data
                .binds
                .iter()
                .find(|b| Some(b.key) == sym && b.mods == mods)
            {
                data.suppressed.insert(keycode);
                return FilterResult::Intercept(Some(bind.action.clone()));
            }
            // Не сочетание: может, клавиша нужна дополнению (Esc прячет
            // спецстол). Пока клавиатуру держит лаунчер — ему.
            if data.exclusive_layer.is_none()
                && let Some(sym) = sym
            {
                let name = xkb::keysym_get_name(sym);
                let modifiers = mods != Mods::default();
                if let Some(action) = data.ext_key(&name, modifiers) {
                    data.suppressed.insert(keycode);
                    return FilterResult::Intercept(Some(action));
                }
            }
            FilterResult::Forward
        });
        if let Some(Some(action)) = action {
            self.run(action);
        }
    }

    /// Нажатие кнопки мыши: фокус окну под курсором; с Mod левая кнопка
    /// тащит окно, правая меняет размер; левая у края окна — тоже размер.
    fn on_press(&mut self, button: u32, serial: Serial) {
        let pointer = self.seat.get_pointer().unwrap();
        let location = pointer.current_location();
        if self.is_locked() {
            return;
        }
        self.focus_monitor_at(location);
        // Панель или лаунчер над окнами: клавиатура — им, если просят.
        if let Some((_, _, layer)) =
            self.layer_surface_under(location, self.layers_above_at(location))
        {
            self.click_layer(&layer);
            return;
        }
        let edge = self.edge_under(location);
        debug!(?location, ?edge, "нажатие");
        if button == BTN_LEFT
            && let Some((id, edges)) = edge
        {
            self.focus_owner(id);
            self.focus_window(Some(id));
            let start = GrabStartData {
                focus: None,
                button,
                location,
            };
            self.start_resize(id, start, serial, edges);
            return;
        }
        let Some(window) = self.window_under(location) else {
            // Мимо окон: щелчок сначала дополнениям (спецстол прячется).
            if let Some(monitor) = self
                .monitors
                .at(location.x, location.y)
                .and_then(|i| self.monitors.get(i))
                .map(|m| m.name.clone())
            {
                let at = alchemist_api::Point::new(location.x as i32, location.y as i32);
                if self.ext_click(&monitor, at) {
                    return;
                }
            }
            if let Some((_, _, layer)) =
                self.layer_surface_under(location, self.layers_below_at(location))
            {
                self.click_layer(&layer);
            }
            return;
        };
        let Some(id) = Self::window_id(&window) else {
            return;
        };
        self.focus_owner(id);
        let mods = Mods::from(&self.seat.get_keyboard().unwrap().modifier_state());
        if mods == self.modkey && matches!(button, BTN_LEFT | BTN_RIGHT) {
            let start = GrabStartData {
                focus: None,
                button,
                location,
            };
            if button == BTN_LEFT {
                self.start_move(id, start, serial);
            } else {
                // Тянем за ближайший к курсору угол.
                let at = alchemist_api::Point::new(location.x as i32, location.y as i32);
                if let Some(rect) = self.window_rect(id) {
                    let area = self.workspace_of(id).and_then(|ws| self.workspace_area(ws));
                    let (ax, ay) = area.map_or((0, 0), |a| (a.x, a.y));
                    let at = alchemist_api::Point::new(at.x - ax, at.y - ay);
                    self.start_resize(id, start, serial, Edges::corner(rect, at));
                }
            }
        }
        self.focus_window(Some(id));
    }

    /// Начать перетаскивание окна. Макету сначала предлагаем окно не
    /// двигать; не умеет — окно вынимается из макета и встанет туда, куда
    /// его бросят.
    pub fn start_move(
        &mut self,
        id: alchemist_api::WindowId,
        start: GrabStartData<Self>,
        serial: Serial,
    ) {
        let Some(initial) = self.windows.get(&id).and_then(|w| self.window_loc(w)) else {
            return;
        };
        if !self.drag_window(id, initial) && !self.lift_window(id) {
            return;
        }
        let pointer = self.seat.get_pointer().unwrap();
        let grab = WindowGrab {
            at: start.location,
            start,
            id,
            drag: Drag::Move(initial),
        };
        pointer.set_grab(self, grab, serial, Focus::Clear);
        self.cursor_status = CursorImageStatus::Named(CursorIcon::Grabbing);
    }

    /// Тянуть окно за края `edges`: плавающее меняет размер само, у окна
    /// макета границы двигает макет.
    pub fn start_resize(
        &mut self,
        id: alchemist_api::WindowId,
        start: GrabStartData<Self>,
        serial: Serial,
        edges: Edges,
    ) {
        let Some(from) = self.window_rect(id) else {
            return;
        };
        if edges.is_empty() {
            return;
        }
        let pointer = self.seat.get_pointer().unwrap();
        let grab = WindowGrab {
            at: start.location,
            start,
            id,
            drag: Drag::Resize(edges, from),
        };
        pointer.set_grab(self, grab, serial, Focus::Clear);
        self.cursor_status = CursorImageStatus::Named(resize_icon(edges));
    }

    /// Курсор у края окна — стрелка размера; ушёл — обычная. Стрелку над
    /// окном рисует само окно.
    fn edge_cursor(&mut self, at: Point<f64, Logical>) {
        match self.edge_under(at) {
            Some((_, edges)) => {
                self.cursor_status = CursorImageStatus::Named(resize_icon(edges));
                self.edge_hover = true;
            }
            None if self.edge_hover => {
                self.edge_hover = false;
                self.cursor_status = CursorImageStatus::default_named();
            }
            None => {}
        }
    }
}

/// Стрелка курсора, когда тянут края `edges`.
fn resize_icon(edges: Edges) -> CursorIcon {
    match (edges.left, edges.right, edges.top, edges.bottom) {
        (true, _, true, _) => CursorIcon::NwResize,
        (_, true, true, _) => CursorIcon::NeResize,
        (true, _, _, true) => CursorIcon::SwResize,
        (_, true, _, true) => CursorIcon::SeResize,
        (true, ..) => CursorIcon::WResize,
        (_, true, ..) => CursorIcon::EResize,
        (_, _, true, _) => CursorIcon::NResize,
        _ => CursorIcon::SResize,
    }
}
