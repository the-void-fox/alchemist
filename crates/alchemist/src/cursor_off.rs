//! Сборка без фичи `cursor-hide`: курсор виден всегда.

use crate::{config::InputConfig, state::Alchemist};

#[derive(Debug)]
pub struct Hiding;

impl Hiding {
    pub fn new(_config: &InputConfig) -> Self {
        Self
    }
}

impl Alchemist {
    pub fn cursor_hidden(&self) -> bool {
        false
    }

    pub fn show_cursor(&mut self) {}

    pub fn cursor_typed(&mut self) {}

    pub fn cursor_config(&mut self, _config: &InputConfig) {}
}
