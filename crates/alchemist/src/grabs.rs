//! Захват мыши: пока зажата кнопка, окно едет за курсором (куда встанет,
//! решает макет) или плавающее окно тянут за край. По мотивам smallvil из
//! Smithay (MIT).

use alchemist_api::{Point, Rect, WindowId};
use smithay::{
    input::pointer::{
        AxisFrame, ButtonEvent, GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent,
        GesturePinchEndEvent, GesturePinchUpdateEvent, GestureSwipeBeginEvent,
        GestureSwipeEndEvent, GestureSwipeUpdateEvent, GrabStartData, MotionEvent, PointerGrab,
        PointerInnerHandle, RelativeMotionEvent,
    },
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point as LogicalPoint},
};

use alchemist_api::Edges;

use crate::state::Alchemist;

/// Что делают с окном.
pub enum Drag {
    /// Двигают; где было окно, когда его взяли, в общих координатах: пока
    /// тащат, оно может сменить и стол, и монитор.
    Move(Point),
    /// Тянут за края; где окно стояло и какого было размера.
    Resize(Edges, Rect),
}

pub struct WindowGrab {
    pub start: GrabStartData<Alchemist>,
    pub id: WindowId,
    pub drag: Drag,
    /// Где курсор сейчас. В `unset` у мыши не спросить: Smithay зовёт его,
    /// держа её замок, и `current_location` ждал бы сам себя.
    pub at: LogicalPoint<f64, Logical>,
}

impl PointerGrab<Alchemist> for WindowGrab {
    fn motion(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        _focus: Option<(WlSurface, LogicalPoint<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // Пока окно тащат, курсор не над клиентом.
        handle.motion(data, None, event);
        self.at = event.location;
        let delta = event.location - self.start.location;
        let delta = Point::new(delta.x.round() as i32, delta.y.round() as i32);
        match self.drag {
            Drag::Move(from) => {
                data.drag_window(self.id, Point::new(from.x + delta.x, from.y + delta.y));
                data.update_drop_hint(self.id, event.location);
            }
            Drag::Resize(edges, from) => data.resize_window(self.id, edges, from, delta),
        }
    }

    fn relative_motion(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        focus: Option<(WlSurface, LogicalPoint<f64, Logical>)>,
        event: &RelativeMotionEvent,
    ) {
        handle.relative_motion(data, focus, event);
    }

    fn button(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        event: &ButtonEvent,
    ) {
        handle.button(data, event);
        if !handle.current_pressed().contains(&self.start.button) {
            handle.unset_grab(self, data, event.serial, event.time, true);
        }
    }

    fn axis(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        details: AxisFrame,
    ) {
        handle.axis(data, details)
    }

    fn frame(&mut self, data: &mut Alchemist, handle: &mut PointerInnerHandle<'_, Alchemist>) {
        handle.frame(data);
    }

    fn gesture_swipe_begin(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        event: &GestureSwipeBeginEvent,
    ) {
        handle.gesture_swipe_begin(data, event)
    }

    fn gesture_swipe_update(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        event: &GestureSwipeUpdateEvent,
    ) {
        handle.gesture_swipe_update(data, event)
    }

    fn gesture_swipe_end(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        event: &GestureSwipeEndEvent,
    ) {
        handle.gesture_swipe_end(data, event)
    }

    fn gesture_pinch_begin(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        event: &GesturePinchBeginEvent,
    ) {
        handle.gesture_pinch_begin(data, event)
    }

    fn gesture_pinch_update(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        event: &GesturePinchUpdateEvent,
    ) {
        handle.gesture_pinch_update(data, event)
    }

    fn gesture_pinch_end(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        event: &GesturePinchEndEvent,
    ) {
        handle.gesture_pinch_end(data, event)
    }

    fn gesture_hold_begin(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        event: &GestureHoldBeginEvent,
    ) {
        handle.gesture_hold_begin(data, event)
    }

    fn gesture_hold_end(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        event: &GestureHoldEndEvent,
    ) {
        handle.gesture_hold_end(data, event)
    }

    fn start_data(&self) -> &GrabStartData<Alchemist> {
        &self.start
    }

    /// Отпустили: может, уже над другим монитором. Плавающее окно
    /// запоминает новое место.
    fn unset(&mut self, data: &mut Alchemist) {
        match self.drag {
            Drag::Move(_) => data.drop_window(self.id, self.at),
            Drag::Resize(..) => data.resize_done(self.id),
        }
        data.grab_done(self.id);
    }
}
