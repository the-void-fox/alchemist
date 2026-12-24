//! Сборка без фичи `animations`: всё сразу на месте.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use alchemist_api::WindowId;
use smithay::{
    desktop::Window,
    utils::{Logical, Point},
};

use super::{AnimationConfig, Closing, Layers, Motion, Snapshot, Switch, Veil};

#[derive(Default)]
pub struct Animator {
    pub config: AnimationConfig,
    /// Размер, который окну назначил макет.
    placed: HashMap<WindowId, (f64, f64)>,
    /// Всегда пусто: таять нечему.
    pub snapshots: HashMap<WindowId, Snapshot>,
}

impl Animator {
    pub fn new(config: AnimationConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    pub fn motion(&self, kind: &str, _: Option<WindowId>) -> Motion {
        self.config.motion(kind, None)
    }

    pub fn set_window(&mut self, _: WindowId, _: Layers) {}

    pub fn place(
        &mut self,
        id: WindowId,
        _: (f64, f64),
        size: Option<(f64, f64)>,
        _: bool,
        _: Duration,
    ) {
        match size {
            Some(size) => self.placed.insert(id, size),
            None => self.placed.remove(&id),
        };
    }

    pub fn stretch(&self, _: WindowId, _: (f64, f64), _: Duration) -> Option<(f64, f64)> {
        None
    }

    pub fn stop_move(&mut self, _: WindowId) {}

    pub fn settle(&mut self, id: WindowId) {
        self.placed.remove(&id);
    }

    pub fn placed_size(&self, id: WindowId) -> Option<(f64, f64)> {
        self.placed.get(&id).copied()
    }

    pub fn offset(&self, _: WindowId, _: Duration) -> (f64, f64) {
        (0.0, 0.0)
    }

    pub fn opened(&mut self, _: WindowId, _: Duration) {}

    pub fn opening(&self, _: WindowId, _: Duration) -> Option<f64> {
        None
    }

    pub fn closing(&self, _: usize) -> impl Iterator<Item = &Closing> {
        std::iter::empty()
    }

    pub fn switch(&self, _: &str) -> Option<&Switch> {
        None
    }

    pub fn veil(&self, _: &str) -> Option<&Veil> {
        None
    }

    pub fn wants_close(&self, _: WindowId) -> bool {
        false
    }

    pub fn closed(&mut self, _: WindowId, _: Snapshot, _: usize, _: Duration) {}

    pub fn switched(
        &mut self,
        _: &str,
        _: Vec<(Window, Point<i32, Logical>)>,
        _: HashSet<WindowId>,
        _: f64,
        _: Duration,
    ) {
    }

    pub fn veiled(
        &mut self,
        _: &str,
        _: usize,
        _: bool,
        _: Vec<(Window, Point<i32, Logical>)>,
        _: Duration,
    ) {
    }

    pub fn forget(&mut self, id: WindowId) {
        self.placed.remove(&id);
    }

    pub fn prune(&mut self, _: Duration) {}

    pub fn active(&self) -> bool {
        false
    }
}
