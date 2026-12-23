//! Ручки плагина: что из его таблицы можно менять из интерфейса.
//!
//! Плагин только описывает — ключ, имя, пояснение и вид выбора. Ядро отдаёт
//! описание по IPC (`alchemist msg --json plugins`), приложение настроек
//! рисует строки в разделе «Плагины» и пишет выбор в Соль, а плагин
//! получает его обычным путём, в `Settings`. Значения по умолчанию — сама
//! таблица плагина ([`Settings::of`]), второй раз их не записывают.
//!
//! ```
//! use alchemist_api::{Knob, Plugin, Settings};
//! use serde::Serialize;
//!
//! #[derive(Serialize)]
//! struct Config { gap: i32 }
//!
//! static PLUGIN: Plugin = Plugin::new("gaps", "Зазоры").with_knobs(
//!     &[Knob::number("gap", "Зазор", "Между окнами", (0.0, 64.0, 1.0), "px")],
//!     || Settings::of(&Config { gap: 8 }),
//! );
//! assert_eq!(PLUGIN.knobs().len(), 1);
//! ```

use serde::Serialize;
use toml::Value;

use crate::{Color, Settings};

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Knob {
    /// Ключ в таблице плагина; вложенный — через точку.
    pub key: &'static str,
    /// Подзаголовок, под которым строки стоят вместе; пусто — без него.
    pub group: &'static str,
    pub name: &'static str,
    pub help: &'static str,
    pub kind: Kind,
    /// Сколько вариантов [`Kind::Flags`] должно остаться включёнными.
    #[serde(skip_serializing_if = "is_zero")]
    pub min: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Чем выбирают.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// `true` или `false`.
    Toggle,
    /// Ползунок. Целое по умолчанию — в Соль пишется целое.
    Number {
        min: f64,
        max: f64,
        step: f64,
        /// «мс», «px» после числа; можно пусто.
        unit: &'static str,
    },
    /// Кнопки: подпись и строка, которая пишется.
    Choice(&'static [(&'static str, &'static str)]),
    /// Несколько из списка: подпись и строка. Пишется список строк в том
    /// порядке, в каком варианты стоят здесь.
    Flags(&'static [(&'static str, &'static str)]),
    /// `"#rrggbb"` или `"#rrggbbaa"`.
    Color,
    /// Строка: команда, имя.
    Text,
}

impl Knob {
    const fn new(key: &'static str, name: &'static str, help: &'static str, kind: Kind) -> Self {
        Self {
            key,
            group: "",
            name,
            help,
            kind,
            min: 0,
        }
    }

    pub const fn toggle(key: &'static str, name: &'static str, help: &'static str) -> Self {
        Self::new(key, name, help, Kind::Toggle)
    }

    /// `range` — от, до и шаг.
    pub const fn number(
        key: &'static str,
        name: &'static str,
        help: &'static str,
        (min, max, step): (f64, f64, f64),
        unit: &'static str,
    ) -> Self {
        let kind = Kind::Number {
            min,
            max,
            step,
            unit,
        };
        Self::new(key, name, help, kind)
    }

    pub const fn choice(
        key: &'static str,
        name: &'static str,
        help: &'static str,
        options: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self::new(key, name, help, Kind::Choice(options))
    }

    pub const fn flags(
        key: &'static str,
        name: &'static str,
        help: &'static str,
        options: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self::new(key, name, help, Kind::Flags(options))
    }

    pub const fn color(key: &'static str, name: &'static str, help: &'static str) -> Self {
        Self::new(key, name, help, Kind::Color)
    }

    pub const fn text(key: &'static str, name: &'static str, help: &'static str) -> Self {
        Self::new(key, name, help, Kind::Text)
    }

    /// Поставить под подзаголовок.
    pub const fn group(mut self, group: &'static str) -> Self {
        self.group = group;
        self
    }

    /// Не давать выключить последние `min` вариантов [`Self::flags`].
    pub const fn at_least(mut self, min: usize) -> Self {
        self.min = min;
        self
    }

    /// Значение ручки в таблице плагина.
    pub fn read<'a>(&self, settings: &'a Settings) -> Option<&'a Value> {
        let mut parts = self.key.split('.');
        let mut value = settings.table().get(parts.next()?)?;
        for part in parts {
            value = value.get(part)?;
        }
        Some(value)
    }

    /// Подходит ли `value` этой ручке: ошибка — для тестов плагина и ядра.
    pub fn check(&self, value: &Value) -> Result<(), String> {
        let fits = match (&self.kind, value) {
            (Kind::Toggle, Value::Boolean(_)) | (Kind::Text, Value::String(_)) => true,
            (Kind::Number { min, max, .. }, Value::Integer(_) | Value::Float(_)) => {
                let n =
                    (value.as_float()).unwrap_or_else(|| value.as_integer().unwrap_or(0) as f64);
                // f32 плагина, записанный в f64, чуть больше или меньше.
                (min - 1e-6..=max + 1e-6).contains(&n)
            }
            (Kind::Choice(options), Value::String(s)) => options.iter().any(|(_, v)| v == s),
            (Kind::Flags(options), Value::Array(list)) => {
                list.len() >= self.min
                    && list.iter().all(|value| {
                        (value.as_str()).is_some_and(|s| options.iter().any(|(_, v)| *v == s))
                    })
            }
            (Kind::Color, Value::String(s)) => s.parse::<Color>().is_ok(),
            _ => false,
        };
        if fits {
            Ok(())
        } else {
            Err(format!("{} = {value}: не подходит ручке", self.key))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knob_reads_nested_keys_and_checks_kinds() {
        let table = "drops = { on = true }\nzoom = 0.5\nwall = \"none\"\nink = \"#102030\"\n";
        let settings = Settings::new(toml::from_str(table).unwrap());
        let on = Knob::toggle("drops.on", "Капли", "");
        assert_eq!(on.read(&settings), Some(&Value::Boolean(true)));
        assert!(on.check(on.read(&settings).unwrap()).is_ok());
        assert!(on.read(&Settings::default()).is_none());

        let zoom = Knob::number("zoom", "", "", (0.1, 1.0, 0.05), "");
        assert!(zoom.check(zoom.read(&settings).unwrap()).is_ok());
        assert!(zoom.check(&Value::Float(1.5)).is_err());
        let wall = Knob::choice("wall", "", "", &[("нет", "none")]);
        assert!(wall.check(wall.read(&settings).unwrap()).is_ok());
        assert!(wall.check(&Value::String("oops".into())).is_err());
        let sides = Knob::flags("sides", "", "", &[("а", "a"), ("б", "b")]).at_least(1);
        let list = |of: &[&str]| Value::Array(of.iter().map(|s| Value::from(*s)).collect());
        assert!(sides.check(&list(&["a", "b"])).is_ok());
        assert!(sides.check(&list(&[])).is_err());
        assert!(sides.check(&list(&["c"])).is_err());
        assert!(sides.check(&Value::String("a".into())).is_err());
        let ink = Knob::color("ink", "", "");
        assert!(ink.check(ink.read(&settings).unwrap()).is_ok());
        assert!(ink.check(&Value::Integer(1)).is_err());
    }
}
