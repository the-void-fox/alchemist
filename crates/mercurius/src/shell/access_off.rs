//! Сборка без фичи `accessibility`: диктору ничего не говорится.

use accesskit::TreeUpdate;
use anyhow::Result;
use smithay_client_toolkit::reexports::calloop::LoopHandle;

use super::{Shell, SurfaceId};

pub struct Requests;

pub fn listen(_: &LoopHandle<'static, Shell>) -> Result<Requests> {
    Ok(Requests)
}

pub struct Access;

impl Access {
    pub fn new(_: &Requests, _: SurfaceId) -> Self {
        Self
    }

    pub fn update(&mut self, _: impl FnOnce() -> TreeUpdate) {}
}
