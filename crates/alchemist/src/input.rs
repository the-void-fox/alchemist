//! Клавиатура и мышь.

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
        KeyState, KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    input::{
        keyboard::Keycode,
        pointer::{
            AxisFrame, ButtonEvent, CursorIcon, CursorImageStatus, Focus, GrabStartData,
            MotionEvent,
        },
    },
    utils::{Logical, Point, SERIAL_COUNTER, Serial, Size, Transform},
};
use tracing::debug;

use alchemist_api::Edges;

use crate::{
    backend::Backend,
    binds::Mods,
    grabs::{Drag, WindowGrab},
    state::Alchemist,
};

/// Левая кнопка мыши (linux/input-event-codes.h).
pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;

impl Alchemist {
    /// Как повёрнут монитор вложенного режима: мышь приходит в точках окна.
    /// Планшету свой монитор не повернуть — он как был.
    fn window_turn(&self) -> Transform {
        match &self.backend {
            Some(Backend::Winit(winit)) => winit.output().current_transform(),
            _ => Transform::Normal,
        }
    }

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
        if let InputEvent::PointerAxis { .. } = &event {
            self.show_cursor();
        }
        // Прокрутка, когда ввод у дополнения (обзор), — ему, в щелчках.
        if let InputEvent::PointerAxis { event } = &event
            && self.input_grab().is_some()
        {
            let steps = |axis| {
                event
                    .amount_v120(axis)
                    .map(|v| v / 120.0)
                    .or_else(|| event.amount(axis).map(|v| v / 15.0))
                    .unwrap_or(0.0)
            };
            self.grabbed_scroll(steps(Axis::Horizontal), steps(Axis::Vertical));
            return;
        }
        // Колесо с модификаторами — может, сочетание: тогда программе его
        // не видеть. Прокрутка тачпада сочетаний не вызывает.
        if let InputEvent::PointerAxis { event } = &event
            && matches!(event.source(), AxisSource::Wheel | AxisSource::WheelTilt)
        {
            let mut taken = false;
            for axis in [Axis::Vertical, Axis::Horizontal] {
                if let Some(v120) = event.amount_v120(axis) {
                    taken |= self.wheel_bind(axis, v120);
                }
            }
            if taken {
                return;
            }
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
                let turn = self.window_turn();
                // Окно вложенного режима само не повёрнуто, монитор — может.
                let window = turn.invert().transform_size(Size::from((a.w, a.h)));
                let at = event.position_transformed(window);
                let location = turn.transform_point_in(at, &window.to_f64())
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
        let pressed = state == ButtonState::Pressed;
        self.show_cursor();
        // Ввод у дополнения (обзор): кнопки — ему.
        if self.input_grab().is_some() {
            self.grabbed_button(button, pressed);
            return;
        }
        // Нажали мимо меню с захватом: меню закрываются, нажатие — обычное.
        if pressed {
            self.press_outside_popup(pointer.current_location());
        }
        if self.button_bind(button, pressed, pointer.is_grabbed()) {
            return;
        }
        if pressed && !pointer.is_grabbed() {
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
        self.show_cursor();
        let pointer = self.seat.get_pointer().unwrap();
        let under = self.surface_under(location);
        let motion = MotionEvent {
            location,
            serial: SERIAL_COUNTER.next_serial(),
            time,
        };
        pointer.motion(self, under, &motion);
        pointer.frame(self);
        if self.input_grab().is_some() {
            self.grabbed_motion(location);
        } else if !pointer.is_grabbed() {
            self.edge_cursor(location);
        }
        // Курсор рисуем сами.
        self.queue_redraw();
    }

    pub fn on_key(&mut self, keycode: Keycode, state: KeyState, time: u32) {
        let keyboard = self.seat.get_keyboard().unwrap();
        let serial = SERIAL_COUNTER.next_serial();
        // Сочетания — в shortcuts.rs; действия — когда клавиатура отпущена.
        let mut todo = Vec::new();
        let mut letter = state == KeyState::Pressed;
        let taken = keyboard.input(self, keycode, state, serial, time, |data, mods, keysym| {
            letter &= !keysym.modified_sym().is_modifier_key();
            data.filter_key(keycode, state, Mods::from(mods), &keysym, &mut todo)
        });
        // Сочетания и сами Shift, Ctrl — не печать.
        if letter && taken.is_none() {
            self.cursor_typed();
        }
        self.run_all(todo);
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
            if let Some(tab) = self.tab_at(location) {
                self.click_tab(tab);
                return;
            }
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
        let Some(initial) = self
            .windows
            .get(&id)
            .and_then(|w| self.window_geometry(w))
            .map(|g| alchemist_api::Point::new(g.loc.x, g.loc.y))
        else {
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
        self.dragged = Some(id);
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
