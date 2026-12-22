//! Сборка без фичи `idle-protocol`: ни ext-idle-notify, ни idle-inhibit —
//! программы не могут запретить сон.

use crate::state::Alchemist;

impl Alchemist {
    pub fn notify_activity(&mut self) {}

    pub fn idle_inhibited(&self) -> bool {
        false
    }
}
