//! Клавиатура и мышь.

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    input::{
        keyboard::{FilterResult, Keycode, keysyms},
        pointer::{AxisFrame, ButtonEvent, Focus, GrabStartData, MotionEvent},
    },
    utils::{Logical, Point, SERIAL_COUNTER, Serial},
    wayland::shell::wlr_layer::Layer,
};

use crate::{
    binds::{Action, Mods},
    grabs::MoveGrab,
    state::Alchemist,
};

/// Левая кнопка мыши (linux/input-event-codes.h).
pub const BTN_LEFT: u32 = 0x110;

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
                let pointer = self.seat.get_pointer().unwrap();
                let location = self.clamp_to_outputs(pointer.current_location() + event.delta());
                self.pointer_to(location, event.time_msec());
                self.hover(location);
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
                let serial = SERIAL_COUNTER.next_serial();
                let button = event.button_code();
                let state = event.state();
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
                        time: event.time_msec(),
                    },
                );
                pointer.frame(self);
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
        // Курсор рисуем сами.
        self.queue_redraw();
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
            match data
                .binds
                .iter()
                .find(|b| Some(b.key) == sym && b.mods == mods)
            {
                Some(bind) => {
                    data.suppressed.insert(keycode);
                    FilterResult::Intercept(Some(bind.action.clone()))
                }
                None => FilterResult::Forward,
            }
        });
        if let Some(Some(action)) = action {
            self.run(action);
        }
    }

    /// Нажатие кнопки мыши: фокус окну под курсором, а с Mod и левой
    /// кнопкой — перетаскивание, если макет его умеет.
    fn on_press(&mut self, button: u32, serial: Serial) {
        let pointer = self.seat.get_pointer().unwrap();
        let location = pointer.current_location();
        if self.is_locked() {
            return;
        }
        self.focus_monitor_at(location);
        // Панель или лаунчер над окнами: клавиатура — им, если просят.
        if let Some((_, _, layer)) =
            self.layer_surface_under(location, &[Layer::Overlay, Layer::Top])
        {
            self.click_layer(&layer);
            return;
        }
        let Some(window) = self.window_under(location) else {
            if let Some((_, _, layer)) =
                self.layer_surface_under(location, &[Layer::Bottom, Layer::Background])
            {
                self.click_layer(&layer);
            }
            return;
        };
        let Some(id) = Self::window_id(&window) else {
            return;
        };
        let mods = Mods::from(&self.seat.get_keyboard().unwrap().modifier_state());
        if button == BTN_LEFT && mods == self.modkey {
            let start = GrabStartData {
                focus: None,
                button,
                location,
            };
            self.start_move(id, start, serial);
        }
        self.focus_window(Some(id));
    }

    /// Начать перетаскивание окна. Макету сначала предлагаем окно не
    /// двигать: если он и этого не умеет, захват не нужен.
    pub fn start_move(
        &mut self,
        id: alchemist_api::WindowId,
        start: GrabStartData<Self>,
        serial: Serial,
    ) {
        let Some(initial) = self.windows.get(&id).and_then(|w| self.window_loc(w)) else {
            return;
        };
        if !self.drag_window(id, initial) {
            return;
        }
        let pointer = self.seat.get_pointer().unwrap();
        pointer.set_grab(self, MoveGrab { start, id, initial }, serial, Focus::Clear);
    }
}
