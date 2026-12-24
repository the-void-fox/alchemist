//! Mercurius — виджеты для Wayland: панели, OSD, настройки. Один вид и одни
//! настройки у всех программ на нём, тема — в `theme.toml`.

pub mod config;
mod config_error;
#[cfg(feature = "construct")]
pub mod construct;
pub mod dnd;
pub mod icons;
pub mod layout;
#[cfg(feature = "liquid")]
pub mod liquid;
pub mod paint;
mod scroll;
pub mod shell;
pub mod text;
pub mod theme;
pub mod ui;
pub mod widget;
pub mod widgets;
