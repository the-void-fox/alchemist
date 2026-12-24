//! Сборка без фичи `screencopy`: экран не снимает никто.

use smithay::output::Output;

use crate::state::Alchemist;

impl Alchemist {
    pub fn serve_screencopy(&mut self, _output: &Output) {}

    pub fn screencopy_output_gone(&mut self, _output: &Output) {}

    pub fn answer_screen(&mut self, _id: u64, _allow: bool) {}

    pub fn screen_asker_gone(&mut self, _plugin: &str) {}
}
