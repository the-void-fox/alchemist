//! Мышь для игр: относительное движение (relative-pointer) и курсор,
//! пойманный окном (pointer-constraints) — прибитый к месту или запертый в
//! области. Через satellite это же получают X11-игры.

use smithay::{
    delegate_pointer_constraints, delegate_relative_pointer,
    input::pointer::{PointerHandle, RelativeMotionEvent},
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point},
    wayland::{
        compositor::RegionAttributes,
        pointer_constraints::{
            PointerConstraint, PointerConstraintsHandler, with_pointer_constraint,
        },
    },
};

use crate::state::Alchemist;

impl PointerConstraintsHandler for Alchemist {
    fn new_constraint(&mut self, surface: &WlSurface, pointer: &PointerHandle<Self>) {
        // Курсор уже над окном — ловим сразу, иначе — когда зайдёт.
        if pointer.current_focus().as_ref() == Some(surface) {
            self.activate_constraint(pointer.current_location());
        }
    }

    fn cursor_position_hint(
        &mut self,
        surface: &WlSurface,
        pointer: &PointerHandle<Self>,
        location: Point<f64, Logical>,
    ) {
        // Игра отпускает прибитый курсор и просит поставить его сюда.
        let active =
            with_pointer_constraint(surface, pointer, |c| c.is_some_and(|c| c.is_active()));
        if !active {
            return;
        }
        if let Some((under, origin)) = self.surface_under(pointer.current_location())
            && &under == surface
        {
            pointer.set_location(origin + location);
        }
    }
}

delegate_pointer_constraints!(Alchemist);
delegate_relative_pointer!(Alchemist);

/// Чем окно держит курсор сейчас.
enum Held {
    Free,
    Locked,
    /// Внутри окна (и области, если задана).
    Confined(Option<RegionAttributes>),
}

impl Alchemist {
    /// Мышь сдвинулась на `delta`. Окну под курсором — само смещение (игры
    /// крутят камеру им), а курсор двигается, если окно его не держит.
    pub fn on_relative_motion(
        &mut self,
        delta: Point<f64, Logical>,
        delta_unaccel: Point<f64, Logical>,
        utime: u64,
        time: u32,
    ) {
        let pointer = self.seat.get_pointer().unwrap();
        let from = pointer.current_location();
        let under = self.surface_under(from);
        let held = under.as_ref().map_or(Held::Free, |(surface, origin)| {
            with_pointer_constraint(surface, &pointer, |c| {
                let Some(c) = c.filter(|c| c.is_active()) else {
                    return Held::Free;
                };
                // Вне своей области ограничение не действует.
                let point = (from - *origin).to_i32_round();
                if !c.region().is_none_or(|r| r.contains(point)) {
                    return Held::Free;
                }
                match &*c {
                    PointerConstraint::Locked(_) => Held::Locked,
                    PointerConstraint::Confined(confined) => {
                        Held::Confined(confined.region().cloned())
                    }
                }
            })
        });
        pointer.relative_motion(
            self,
            under.clone(),
            &RelativeMotionEvent {
                delta,
                delta_unaccel,
                utime,
            },
        );

        let mut to = self.clamp_to_outputs(from + delta);
        match (&held, &under) {
            (Held::Locked, _) => {
                pointer.frame(self);
                return;
            }
            (Held::Confined(region), Some((surface, origin))) => {
                // Не выпускаем: сначала весь сдвиг, потом по одной оси —
                // так курсор скользит вдоль края, а не застревает.
                let inside = |state: &Self, at: Point<f64, Logical>| {
                    state.surface_under(at).is_some_and(|(s, _)| &s == surface)
                        && region
                            .as_ref()
                            .is_none_or(|r| r.contains((at - *origin).to_i32_round()))
                };
                let candidates = [to, Point::from((to.x, from.y)), Point::from((from.x, to.y))];
                match candidates.into_iter().find(|&at| inside(self, at)) {
                    Some(at) => to = at,
                    None => {
                        pointer.frame(self);
                        return;
                    }
                }
            }
            _ => {}
        }
        self.pointer_to(to, time);
        self.hover(to);
        self.activate_constraint(to);
    }

    /// Курсор зашёл в окно, которое просило его поймать: ловим.
    pub fn activate_constraint(&mut self, at: Point<f64, Logical>) {
        if self.is_locked() {
            return;
        }
        let pointer = self.seat.get_pointer().unwrap();
        let Some((surface, origin)) = self.surface_under(at) else {
            return;
        };
        with_pointer_constraint(&surface, &pointer, |c| {
            if let Some(c) = c
                && !c.is_active()
            {
                let point = (at - origin).to_i32_round();
                if c.region().is_none_or(|r| r.contains(point)) {
                    c.activate();
                }
            }
        });
    }
}
