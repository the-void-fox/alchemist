//! API плагинов Alchemist.
//!
//! Ядро композитора не знает, как раскладывать окна: это решают макеты из
//! плагинов. Возможности поверх столов (спецстолы, закреплённые окна) — тоже
//! плагины, дополнения (`Extension`): ядро даёт им механизм, они решают,
//! когда им пользоваться. Плагин — крейт, который отдаёт `pub static PLUGIN: Plugin`.
//! В сборку его включает cargo-фича ядра с тем же именем, а невключённого
//! плагина нет ни в бинаре, ни на диске.
//!
//! Крейт не зависит от smithay: макет — чистая логика над прямоугольниками,
//! и его можно проверить тестами без композитора.

mod color;
mod decor;
mod effect;
mod extension;
mod geometry;
mod knob;
mod layout;
mod place;
mod settings;
mod tween;
mod view;

pub use color::Color;
pub use decor::{Decorated, Ornament, Picture};
pub use effect::{Effect, Subject, Transition, Uniform};
pub use extension::{
    Core, Extension, Key, Opened, Overlay, Permission, PermissionRequest, WorkspaceId,
};
pub use geometry::{Direction, Edges, Insets, Point, Rect, Size};
pub use knob::{Kind, Knob};
pub use layout::{
    Command, Ctx, Hint, Layout, Placement, Response, TabBar, WindowId, WindowInfo, neighbor,
};
pub use place::{Anchor, Fields, MIN_SIZE, Place};
pub use settings::Settings;
pub use tween::Tween;
pub use view::{Button, Element, Input, Modifiers, View, map_rect};

/// Создаёт макет для одного рабочего стола из настроек плагина.
pub type LayoutFactory = fn(&Settings) -> Result<Box<dyn Layout>, String>;

/// Создаёт дополнение, одно на весь сеанс, из настроек плагина.
pub type ExtensionFactory = fn(&Settings) -> Result<Box<dyn Extension>, String>;

/// Подкоманда `alchemist <имя> …` от плагина: работает без композитора и
/// печатает то, что вернула.
#[derive(Clone, Copy, Debug)]
pub struct Cli {
    pub name: &'static str,
    /// Строка для `alchemist --help`: «аргументы — что делает».
    pub about: &'static str,
    pub run: fn(&[String]) -> Result<String, String>,
}

/// Описание плагина.
///
/// Собирается через [`Plugin::new`] и методы-строители, а не литералом: так
/// новые возможности (анимации, рамки, эффекты) добавятся новыми полями, не
/// ломая уже написанные плагины.
pub struct Plugin {
    name: &'static str,
    about: &'static str,
    layout: Option<LayoutFactory>,
    commands: &'static [&'static str],
    extension: Option<ExtensionFactory>,
    actions: &'static [&'static str],
    rule_keys: &'static [&'static str],
    cli: &'static [Cli],
    knobs: &'static [Knob],
    defaults: Option<fn() -> Settings>,
}

impl Plugin {
    /// `name` — имя в конфиге: в списке `plugins`, в команде `layout <имя>` и
    /// в таблице `[имя]` с настройками плагина.
    pub const fn new(name: &'static str, about: &'static str) -> Self {
        Self {
            name,
            about,
            layout: None,
            commands: &[],
            extension: None,
            actions: &[],
            rule_keys: &[],
            cli: &[],
            knobs: &[],
            defaults: None,
        }
    }

    /// Плагин даёт макет окон.
    pub const fn with_layout(mut self, factory: LayoutFactory) -> Self {
        self.layout = Some(factory);
        self
    }

    /// Свои команды макета (`Command::Custom`). Ядро проверяет по ним
    /// сочетания клавиш при запуске, чтобы опечатка не прошла молча.
    pub const fn with_commands(mut self, commands: &'static [&'static str]) -> Self {
        self.commands = commands;
        self
    }

    /// Плагин даёт дополнение.
    pub const fn with_extension(mut self, factory: ExtensionFactory) -> Self {
        self.extension = Some(factory);
        self
    }

    /// Действия дополнения для `[binds]`: ядро отдаёт их `Extension::action`.
    pub const fn with_actions(mut self, actions: &'static [&'static str]) -> Self {
        self.actions = actions;
        self
    }

    /// Ключи `[[rules]]`, которые читает дополнение (`pin`, `special`).
    pub const fn with_rule_keys(mut self, keys: &'static [&'static str]) -> Self {
        self.rule_keys = keys;
        self
    }

    /// Подкоманды `alchemist <имя>`.
    pub const fn with_cli(mut self, cli: &'static [Cli]) -> Self {
        self.cli = cli;
        self
    }

    /// Что из таблицы плагина меняют в приложении настроек. `defaults` —
    /// вся таблица по умолчанию: `|| Settings::of(&Config::default())`.
    pub const fn with_knobs(mut self, knobs: &'static [Knob], defaults: fn() -> Settings) -> Self {
        self.knobs = knobs;
        self.defaults = Some(defaults);
        self
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn about(&self) -> &'static str {
        self.about
    }

    pub fn layout(&self) -> Option<LayoutFactory> {
        self.layout
    }

    pub fn commands(&self) -> &'static [&'static str] {
        self.commands
    }

    pub fn extension(&self) -> Option<ExtensionFactory> {
        self.extension
    }

    pub fn actions(&self) -> &'static [&'static str] {
        self.actions
    }

    pub fn rule_keys(&self) -> &'static [&'static str] {
        self.rule_keys
    }

    pub fn cli(&self) -> &'static [Cli] {
        self.cli
    }

    pub fn knobs(&self) -> &'static [Knob] {
        self.knobs
    }

    /// Таблица плагина по умолчанию; без ручек — пустая.
    pub fn defaults(&self) -> Settings {
        self.defaults.map(|f| f()).unwrap_or_default()
    }
}
