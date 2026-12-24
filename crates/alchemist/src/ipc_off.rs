//! Сборка без фичи `ipc`: ни сокета, ни `alchemist msg`.

use std::{ffi::OsStr, path::Path};

use anyhow::{Result, bail};
use serde::Deserialize;
use smithay::reexports::calloop::LoopHandle;

use crate::state::Alchemist;

pub const SOCKET_VAR: &str = "ALCHEMIST_SOCKET";

/// Таблица `[ipc]` только разбирается: конфиг не должен стать ошибочным.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
#[allow(dead_code)]
pub struct IpcConfig {
    pub enabled: Option<bool>,
    pub input: bool,
}

/// Такого не бывает: сокет не открывается.
pub enum Ipc {}

impl Ipc {
    pub fn start(_: &OsStr, _: &LoopHandle<'static, Alchemist>, _: &IpcConfig) -> Option<Self> {
        None
    }

    pub fn path(&self) -> &Path {
        match *self {}
    }
}

impl Alchemist {
    pub fn ipc_titles_changed(&mut self) {}

    pub fn ipc_events(&mut self) {}
}

pub fn msg(_: &[String]) -> Result<()> {
    bail!("этот Alchemist собран без ipc: команды msg нет")
}
