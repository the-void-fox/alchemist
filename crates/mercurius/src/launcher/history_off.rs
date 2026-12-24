//! Сборка без фичи `launcher-history`: что открывали, не помнится.

pub struct History;

impl History {
    pub fn load(_enabled: bool) -> Self {
        Self
    }

    pub fn boost(&self, _key: &str) -> f64 {
        0.0
    }

    pub fn used(&mut self, _key: &str) {}
}
