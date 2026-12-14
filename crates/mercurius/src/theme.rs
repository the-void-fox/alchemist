//! Тема: цвета, шрифт, формы и анимации. Одна на все программы.

use std::{collections::BTreeMap, path::PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer};
use transmutatio::{Motion, MotionConfig};

const DEFAULT: &str = include_str!("../theme.toml");

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Theme {
    pub colors: Colors,
    pub font: Font,
    pub shape: Shape,
    pub icons: IconTheme,
    /// Анимации по слоям: `default`, вид, вид.что, `#id`, `#id.что`.
    pub motion: BTreeMap<String, MotionConfig>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Colors {
    pub background: Rgba,
    pub surface: Rgba,
    pub surface_hover: Rgba,
    pub surface_pressed: Rgba,
    pub text: Rgba,
    pub text_muted: Rgba,
    pub accent: Rgba,
    pub accent_text: Rgba,
    pub focus: Rgba,
    pub selection: Rgba,
    pub card: Rgba,
    pub separator: Rgba,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Font {
    pub family: String,
    pub size: f32,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct IconTheme {
    /// Тема значков freedesktop: Adwaita, Papirus…
    pub theme: String,
    /// Размер значка в логических точках.
    pub size: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Shape {
    pub radius: f64,
    pub padding: f64,
    pub spacing: f64,
}

impl Default for Theme {
    fn default() -> Self {
        Self::parse(None).expect("встроенная тема разбирается всегда")
    }
}

impl Theme {
    /// Тема пользователя поверх встроенной: `--theme ПУТЬ` или
    /// `$XDG_CONFIG_HOME/mercurius/theme.toml`. Файла нет — встроенная.
    pub fn load(path: Option<PathBuf>) -> Result<Self> {
        let path = path.or_else(|| {
            let dir = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
            Some(dir.join("mercurius/theme.toml")).filter(|p| p.exists())
        });
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let text =
            std::fs::read_to_string(&path).with_context(|| format!("тема {}", path.display()))?;
        Self::parse(Some(&text)).with_context(|| format!("тема {}", path.display()))
    }

    /// Встроенная тема, поверх — `user`: таблицы сливаются вглубь, так что
    /// хватает одного поменянного цвета.
    pub fn parse(user: Option<&str>) -> Result<Self> {
        let mut table: toml::Table = toml::from_str(DEFAULT)?;
        if let Some(user) = user {
            merge(&mut table, toml::from_str(user)?);
        }
        let theme: Self = toml::Value::Table(table).try_into()?;
        for (name, layer) in &theme.motion {
            if let Err(e) = layer.check() {
                bail!("[motion.\"{name}\"] {e}");
            }
        }
        Ok(theme)
    }

    /// Анимация `what` у виджета вида `kind` с именем `id`. Слои:
    /// `default` → `kind` → `kind.what` → `#id` → `#id.what`.
    pub fn motion(&self, kind: &str, what: &str, id: &str) -> Motion {
        let names = [
            "default".to_string(),
            kind.to_string(),
            format!("{kind}.{what}"),
            format!("#{id}"),
            format!("#{id}.{what}"),
        ];
        Motion::default().with(names.iter().filter_map(|n| self.motion.get(n)))
    }
}

fn merge(base: &mut toml::Table, over: toml::Table) {
    for (key, value) in over {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(base)), toml::Value::Table(over)) => merge(base, over),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Цвет sRGB с прозрачностью, в конфиге — "#rrggbb" или "#rrggbbaa".
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgba(pub [u8; 4]);

impl Rgba {
    pub fn parse(s: &str) -> Option<Self> {
        let hex = s.strip_prefix('#')?;
        let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
        match hex.len() {
            6 => Some(Self([byte(0)?, byte(2)?, byte(4)?, 255])),
            8 => Some(Self([byte(0)?, byte(2)?, byte(4)?, byte(6)?])),
            _ => None,
        }
    }

    /// Между `self` и `other`: `t` = 0 — свой, 1 — чужой.
    /// Прозрачнее: `t` = 1 — как есть, 0 — совсем не видно.
    pub fn fade(self, t: f64) -> Self {
        let mut c = self;
        c.0[3] = (f64::from(c.0[3]) * t.clamp(0.0, 1.0)).round() as u8;
        c
    }

    pub fn mix(self, other: Self, t: f64) -> Self {
        let t = t.clamp(0.0, 1.0);
        let mut out = [0; 4];
        for (i, o) in out.iter_mut().enumerate() {
            let (a, b) = (f64::from(self.0[i]), f64::from(other.0[i]));
            *o = (a + (b - a) * t).round() as u8;
        }
        Self(out)
    }

    pub fn color(self) -> vello_cpu::peniko::Color {
        let [r, g, b, a] = self.0;
        vello_cpu::peniko::Color::from_rgba8(r, g, b, a)
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Self::parse(&s).ok_or_else(|| {
            serde::de::Error::custom(format!("«{s}» — не цвет: нужно #rrggbb или #rrggbbaa"))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn default_theme_parses() {
        let theme = Theme::default();
        assert_eq!(theme.colors.text, Rgba::parse("#e8e6e3").unwrap());
    }

    #[test]
    fn user_theme_changes_only_what_it_sets() {
        let theme = Theme::parse(Some("[colors]\naccent = \"#ff0000\"\n")).unwrap();
        assert_eq!(theme.colors.accent, Rgba([255, 0, 0, 255]));
        assert_eq!(theme.colors.text, Theme::default().colors.text);
        assert!(Theme::parse(Some("[colors]\naccent = \"red\"\n")).is_err());
        assert!(Theme::parse(Some("[shape]\nradios = 1.0\n")).is_err());
    }

    #[test]
    fn motion_layers_go_down_to_one_widget() {
        let theme = Theme::parse(Some(
            "[motion.button]\nduration = 300\n\n[motion.\"#ok.hover\"]\nenabled = false\n",
        ))
        .unwrap();
        let other = theme.motion("button", "hover", "cancel");
        assert_eq!(other.duration, Duration::from_millis(300));
        assert!(other.enabled);
        assert!(!theme.motion("button", "hover", "ok").enabled);
        assert!(theme.motion("button", "press", "ok").enabled);
        assert_eq!(
            theme.motion("slider", "move", "volume").duration,
            Duration::from_millis(180)
        );
    }
}
