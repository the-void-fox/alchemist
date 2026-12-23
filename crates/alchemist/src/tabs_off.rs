//! Сборка без фичи `tabs`: окна-вкладки работают, но полосок не видно —
//! листают их клавишами.

use alchemist_api::{Placement, Rect, TabBar, WindowId};
use smithay::{
    desktop::Window,
    utils::{Logical, Point},
};

use crate::{backend::WindowElement, state::Alchemist};

impl Alchemist {
    pub fn set_tabs(&mut self, _: usize, _: Rect, _: Vec<TabBar>, _: &[Placement]) {}

    pub fn prune_tabs(&mut self) {}

    pub fn tab_at(&self, _: Point<f64, Logical>) -> Option<WindowId> {
        None
    }

    pub fn click_tab(&mut self, _: WindowId) {}

    pub fn push_tabs(
        &self,
        _: &mut Vec<WindowElement>,
        _: &Window,
        _: Point<f64, Logical>,
        _scale: f64,
        _alpha: f64,
    ) {
    }
}
