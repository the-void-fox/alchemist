//! Захват мыши: окно едет за курсором, пока зажата левая кнопка. Куда оно
//! встанет, решает макет. По мотивам smallvil из Smithay (MIT).

use alchemist_api::{Point, WindowId};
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

use crate::{input::BTN_LEFT, state::Alchemist};

pub struct MoveGrab {
    pub start: GrabStartData<Alchemist>,
    pub id: WindowId,
    /// Где было окно, когда его взяли.
    pub initial: Point,
}

impl PointerGrab<Alchemist> for MoveGrab {
    fn motion(
        &mut self,
        data: &mut Alchemist,
        handle: &mut PointerInnerHandle<'_, Alchemist>,
        _focus: Option<(WlSurface, LogicalPoint<f64, Logical>)>,
        event: &MotionEvent,
    ) {
        // Пока окно тащат, курсор не над клиентом.
        handle.motion(data, None, event);
        let delta = event.location - self.start.location;
        let to = Point::new(
            self.initial.x + delta.x.round() as i32,
            self.initial.y + delta.y.round() as i32,
        );
        data.drag_window(self.id, to);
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
        if !handle.current_pressed().contains(&BTN_LEFT) {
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

    /// Отпустили: может, уже над другим монитором.
    fn unset(&mut self, data: &mut Alchemist) {
        data.drop_window(self.id);
    }
}
