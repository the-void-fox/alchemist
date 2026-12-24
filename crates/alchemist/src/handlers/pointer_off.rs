//! Сборка без фичи `pointer-extras`: относительного движения и пойманного
//! курсора нет, мышь просто двигает курсор.

use smithay::utils::{Logical, Point};

use crate::state::Alchemist;

impl Alchemist {
    pub fn on_relative_motion(
        &mut self,
        delta: Point<f64, Logical>,
        _delta_unaccel: Point<f64, Logical>,
        _utime: u64,
        time: u32,
    ) {
        let from = self.seat.get_pointer().unwrap().current_location();
        let to = self.clamp_to_outputs(from + delta);
        self.pointer_to(to, time);
        self.hover(to);
    }
}
