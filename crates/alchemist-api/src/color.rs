//! Цвет из конфига: `"#rrggbb"` или `"#rrggbbaa"`.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Цвет RGBA, каждая составляющая от 0 до 1, прозрачность не умножена.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub [f32; 4]);

impl Color {
    /// Из `0xRRGGBBAA`.
    pub const fn rgba(v: u32) -> Self {
        const fn c(v: u32, shift: u32) -> f32 {
            ((v >> shift) & 0xff) as f32 / 255.0
        }
        Self([c(v, 24), c(v, 16), c(v, 8), c(v, 0)])
    }

    /// Прозрачнее в `alpha` раз: 0 — не видно, 1 — как был.
    pub fn faded(self, alpha: f32) -> Self {
        let [r, g, b, a] = self.0;
        Self([r, g, b, a * alpha.clamp(0.0, 1.0)])
    }
}

impl FromStr for Color {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let bad = || format!("«{s}» — не цвет: нужно \"#rrggbb\" или \"#rrggbbaa\"");
        let hex = s.strip_prefix('#').ok_or_else(bad)?;
        let v = u32::from_str_radix(hex, 16).map_err(|_| bad())?;
        match hex.len() {
            6 => Ok(Self::rgba(v << 8 | 0xff)),
            8 => Ok(Self::rgba(v)),
            _ => Err(bad()),
        }
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [r, g, b, a] = self.0.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
        write!(f, "#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

impl Serialize for Color {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex() {
        assert_eq!("#ff0000".parse(), Ok(Color([1.0, 0.0, 0.0, 1.0])));
        assert_eq!(
            "#00000080".parse::<Color>().unwrap().to_string(),
            "#00000080"
        );
        assert!("ff0000".parse::<Color>().is_err());
        assert!("#ff00".parse::<Color>().is_err());
        assert!("#gg0000".parse::<Color>().is_err());
    }
}
