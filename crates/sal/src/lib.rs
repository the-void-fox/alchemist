//! Соль: запоминает выбор из интерфейса и то, что программы помнят сами, —
//! на Nix, только данными. Строки из её файлов можно перенести в
//! `configuration.nix` простым копированием.
//!
//! Устройство — в DESIGN.md рядом.

mod key;
mod nix;
mod store;
mod watch;

pub use key::{parse as parse_key, render as key};
pub use nix::SyntaxError;
pub use serde_json::Value;
pub use store::{SYSTEM, State, Values};
pub use watch::Watch;

/// Значение текстом Nix — так, как Соль пишет его в файл.
pub fn to_nix(value: &Value) -> Result<String> {
    nix::render(value, "").map_err(Error::Value)
}

/// Сдвиг текста вправо на `spaces` пробелов: так строки из `freeze`
/// вставляются в `configuration.nix` на нужную глубину. Пустые строки не
/// трогаются, при 0 текст не меняется. Строки Nix с переводом внутри
/// печатаются с `\n` в кавычках, поэтому сдвиг не меняет значения.
pub fn indent(text: &str, spaces: usize) -> String {
    nix::indent(text, spaces)
}

/// Значение в TOML. `null` в TOML нет: такой ключ просто не задан.
pub fn to_toml(value: &Value) -> Option<toml::Value> {
    Some(match value {
        Value::Null => return None,
        Value::Bool(b) => toml::Value::Boolean(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => toml::Value::Integer(i),
            None => toml::Value::Float(n.as_f64()?),
        },
        Value::String(s) => toml::Value::String(s.clone()),
        Value::Array(items) => toml::Value::Array(items.iter().filter_map(to_toml).collect()),
        Value::Object(map) => toml::Value::Table(
            map.iter()
                .filter_map(|(k, v)| Some((k.clone(), to_toml(v)?)))
                .collect(),
        ),
    })
}

/// Значение из текста Nix; только данные.
pub fn from_nix(text: &str) -> Result<Value, SyntaxError> {
    nix::parse_value(text)
}

use std::fmt;
use std::io;
use std::path::PathBuf;

/// Что пошло не так.
#[derive(Debug)]
pub enum Error {
    /// Файл не прочитать или не записать.
    Io { path: PathBuf, error: io::Error },
    /// В файле не Nix или не одни данные.
    Syntax { path: PathBuf, error: SyntaxError },
    /// Ключ закреплён в конфиге: поменять его можно только там.
    Locked { key: String, at: String },
    /// Ключ записан с ошибкой.
    Key(String),
    /// Значение не записать как данные Nix или не прочитать в нужный тип.
    Value(String),
    /// Имя программы не годится для имени файла.
    Name(String),
    /// Не найти папку: нет `HOME`.
    NoHome,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, error } => write!(f, "{}: {error}", path.display()),
            Self::Syntax { path, error } => write!(
                f,
                "{}:{}:{}: {}",
                path.display(),
                error.line,
                error.column,
                error.message
            ),
            Self::Locked { key, at } => {
                write!(f, "«{key}» закреплено в {at}: поменять можно только там")
            }
            Self::Key(message) | Self::Value(message) => f.write_str(message),
            Self::Name(name) => write!(
                f,
                "имя программы «{name}»: нужны латиница, цифры, «-», «_» и «.», первым — буква или цифра"
            ),
            Self::NoHome => f.write_str("не найти домашнюю папку: нет HOME"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            _ => None,
        }
    }
}
