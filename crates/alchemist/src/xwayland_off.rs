//! Сборка без X11 (без фичи `x11`): ни satellite, ни DISPLAY. Таблица
//! `[xwayland]` в конфиге не действует — о ней одно предупреждение.

use serde::Deserialize;
use smithay::reexports::calloop::LoopHandle;
use tracing::warn;

use crate::state::Alchemist;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(transparent)]
pub struct XwaylandConfig(toml::Table);

pub struct Xwayland;

impl Xwayland {
    pub fn setup(config: &XwaylandConfig, _: &LoopHandle<'static, Alchemist>) -> Option<Self> {
        if !config.0.is_empty() {
            warn!("Alchemist собран без X11: [xwayland] не действует");
        }
        None
    }
}

impl Alchemist {
    pub fn x_display(&self) -> Option<&str> {
        None
    }
}
