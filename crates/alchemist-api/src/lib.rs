//! API плагинов Alchemist.
//!
//! Ядро композитора не знает, как раскладывать окна: это решают макеты из
//! плагинов. Плагин — крейт, который отдаёт `pub static PLUGIN: Plugin`.
//! В сборку его включает cargo-фича ядра с тем же именем, а невключённого
//! плагина нет ни в бинаре, ни на диске.
//!
//! Крейт не зависит от smithay: макет — чистая логика над прямоугольниками,
//! и его можно проверить тестами без композитора.

mod geometry;
mod layout;
mod settings;

pub use geometry::{Direction, Edges, Point, Rect, Size};
pub use layout::{Command, Ctx, Layout, Placement, Response, WindowId, WindowInfo, neighbor};
pub use settings::Settings;

/// Создаёт макет для одного рабочего стола из настроек плагина.
pub type LayoutFactory = fn(&Settings) -> Result<Box<dyn Layout>, String>;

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
}
