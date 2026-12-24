//! Режим питания — для карточки заряда и настроек.

#[cfg(any(feature = "bar-power-profiles", feature = "settings-power"))]
mod daemon;

#[cfg(any(feature = "bar-power-profiles", feature = "settings-power"))]
pub use daemon::Daemon;

/// Режимы питания: какие есть и который сейчас.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profiles {
    pub names: Vec<String>,
    pub active: String,
}

pub fn profile_name(profile: &str) -> &str {
    match profile {
        "power-saver" => "экономия",
        "balanced" => "баланс",
        "performance" => "мощность",
        other => other,
    }
}
