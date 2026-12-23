use serde::{Serialize, de::DeserializeOwned};

/// Настройки плагина — таблица `[имя]` из конфига Alchemist.
#[derive(Clone, Debug, Default)]
pub struct Settings(toml::Table);

impl Settings {
    pub fn new(table: toml::Table) -> Self {
        Self(table)
    }

    /// Из структуры плагина: таблица по умолчанию для ручек. Поля `None` в
    /// неё не попадают.
    pub fn of(config: &impl Serialize) -> Self {
        Self(toml::Table::try_from(config).expect("настройки плагина — таблица"))
    }

    pub fn table(&self) -> &toml::Table {
        &self.0
    }

    /// Разобрать в структуру плагина. Чтобы опечатка в конфиге не прошла
    /// молча, ставьте ей `#[serde(deny_unknown_fields)]`.
    pub fn parse<T: DeserializeOwned>(&self) -> Result<T, String> {
        toml::Value::Table(self.0.clone())
            .try_into()
            .map_err(|e: toml::de::Error| e.message().to_string())
    }
}
