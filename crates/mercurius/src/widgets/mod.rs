//! Виджеты. Каждый — в своём файле; новые добавляются по надобности.

mod button;
mod dnd;
mod input;
mod label;
mod slider;

pub use button::Button;
pub use dnd::{Chip, DropZone};
pub use input::TextInput;
pub use label::Label;
pub use slider::Slider;
