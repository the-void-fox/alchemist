//! Сборка без фичи `shortcuts-inhibit`: программы сочетания не забирают.

use tracing::info;

use crate::state::Alchemist;

impl Alchemist {
    pub fn shortcuts_inhibited(&self) -> bool {
        false
    }

    pub fn toggle_shortcuts_inhibit(&mut self) {
        info!("Alchemist собран без shortcuts-inhibit: сочетания и так свои");
    }
}
