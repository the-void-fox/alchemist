//! Громкость и яркость — для панели и OSD. Громкость — через `wpctl`
//! (PipeWire), яркость — через logind (`SetBrightness`): без прав root и
//! без сторонних утилит.

#[cfg(feature = "settings-sound")]
pub mod check;
#[cfg(all(feature = "bar-cards", feature = "bar-audio"))]
pub mod devices;
#[cfg(feature = "settings-sound")]
pub mod graph;
#[cfg(any(feature = "bar-wave", feature = "settings-sound"))]
pub mod listen;

use std::process::Command;
#[cfg(any(feature = "bar", feature = "osd"))]
use std::{fs, path::PathBuf};

#[cfg(any(feature = "bar", feature = "osd"))]
#[derive(Clone, Debug, PartialEq)]
pub struct Audio {
    /// 0–150 и выше (PipeWire умеет больше 100 %).
    pub percent: u32,
    pub muted: bool,
}

#[cfg(any(feature = "bar", feature = "osd"))]
/// Громкость выхода по умолчанию.
pub fn get() -> Option<Audio> {
    let out = Command::new("wpctl")
        .args(["get-volume", "@DEFAULT_AUDIO_SINK@"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| parse_volume(&String::from_utf8_lossy(&out.stdout)))
        .flatten()
}

#[cfg(any(feature = "bar", feature = "osd"))]
/// Громче или тише на `step` процентов, не выше `max`.
pub fn change(up: bool, step: u32, max: u32) {
    let limit = format!("{:.2}", f64::from(max) / 100.0);
    let change = format!("{}%{}", step.clamp(1, 50), if up { "+" } else { "-" });
    run(&["set-volume", "-l", &limit, "@DEFAULT_AUDIO_SINK@", &change]);
    // Громче — значит и звук включить.
    if up {
        run(&["set-mute", "@DEFAULT_AUDIO_SINK@", "0"]);
    }
}

#[cfg(any(feature = "bar", feature = "osd"))]
pub fn toggle_mute() {
    run(&["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]);
}

fn run(args: &[&str]) {
    if let Err(e) = Command::new("wpctl").args(args).status() {
        tracing::warn!("wpctl: {e}");
    }
}

#[cfg(any(feature = "bar", feature = "osd"))]
/// «Volume: 0.36» или «Volume: 0.36 [MUTED]».
fn parse_volume(text: &str) -> Option<Audio> {
    let rest = text.trim().strip_prefix("Volume:")?.trim();
    let number: f64 = rest.split_whitespace().next()?.parse().ok()?;
    Some(Audio {
        percent: (number * 100.0).round() as u32,
        muted: rest.contains("[MUTED]"),
    })
}

#[cfg(any(feature = "bar", feature = "osd"))]
/// Подсветка экрана: первая из /sys/class/backlight.
#[allow(dead_code)]
pub struct Backlight {
    pub name: String,
    dir: PathBuf,
}

#[cfg(any(feature = "bar", feature = "osd"))]
#[allow(dead_code)]
impl Backlight {
    pub fn find() -> Option<Self> {
        let mut found: Vec<_> = fs::read_dir("/sys/class/backlight")
            .ok()?
            .flatten()
            .map(|e| e.path())
            .collect();
        found.sort();
        let dir = found.into_iter().next()?;
        Some(Self {
            name: dir.file_name()?.to_string_lossy().into_owned(),
            dir,
        })
    }

    fn read(&self, file: &str) -> Option<u32> {
        fs::read_to_string(self.dir.join(file))
            .ok()?
            .trim()
            .parse()
            .ok()
    }

    /// Яркость, 0–100.
    pub fn percent(&self) -> Option<u32> {
        let max = self.read("max_brightness")?.max(1);
        Some((f64::from(self.read("brightness")?) * 100.0 / f64::from(max)).round() as u32)
    }

    /// Ярче или темнее на `step` процентов, не темнее 1 %: чёрный экран не
    /// вернуть, не видя его.
    #[cfg(feature = "osd")]
    pub fn change(&self, up: bool, step: u32) -> anyhow::Result<()> {
        let max = self.read("max_brightness").unwrap_or(1).max(1);
        let now = self.read("brightness").unwrap_or(0);
        let delta = (f64::from(max) * f64::from(step) / 100.0).round().max(1.0) as i64;
        let floor = (f64::from(max) / 100.0).ceil() as i64;
        let to = (i64::from(now) + if up { delta } else { -delta }).clamp(floor, i64::from(max));
        let bus = zbus::blocking::Connection::system()?;
        bus.call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1/session/auto",
            Some("org.freedesktop.login1.Session"),
            "SetBrightness",
            &("backlight", self.name.as_str(), to as u32),
        )?;
        Ok(())
    }
}

#[cfg(all(test, any(feature = "bar", feature = "osd")))]
mod tests {
    use super::*;

    #[test]
    fn volume_parses() {
        assert_eq!(
            parse_volume("Volume: 0.36\n"),
            Some(Audio {
                percent: 36,
                muted: false
            })
        );
        assert_eq!(
            parse_volume("Volume: 1.00 [MUTED]").map(|a| a.muted),
            Some(true)
        );
        assert_eq!(parse_volume("garbage"), None);
    }
}
