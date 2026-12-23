//! Сборка без экрана блокировки (без фичи `session-lock`): глобала
//! ext-session-lock нет, сеанс никогда не заблокирован.

use smithay::{
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{Logical, Point},
    wayland::session_lock::LockSurface,
};

use crate::state::Alchemist;

impl Alchemist {
    pub fn is_locked(&self) -> bool {
        false
    }

    pub fn lock_pending(&self) -> bool {
        false
    }

    pub fn lock_keyboard_target(&self) -> Option<WlSurface> {
        None
    }

    pub fn lock_surface(&self, _name: &str) -> Option<&LockSurface> {
        None
    }

    pub fn all_lock_surfaces(&self) -> impl Iterator<Item = &LockSurface> {
        std::iter::empty()
    }

    pub fn forget_lock_surface(&mut self, _name: &str) {}

    pub fn resize_lock_surface(&self, _output: &Output) {}

    pub fn lock_frame_shown(&mut self, _name: &str) {}

    pub fn lock_surface_under(
        &self,
        _pos: Point<f64, Logical>,
    ) -> Option<(WlSurface, Point<f64, Logical>)> {
        None
    }
}
