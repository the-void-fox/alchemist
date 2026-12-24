//! Анимации: кривые, время и то, что сейчас движется.
//!
//! Раскладка всегда ставит окна сразу на место — по нему считаются клики и
//! фокус. Анимация меняет только картинку: пока она идёт, окно рисуется со
//! сдвигом, прозрачностью или масштабом, и каждый кадр сдвиг меньше. Кончились
//! анимации — кончились и лишние кадры.

use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};

use alchemist_api::WindowId;
use serde::{Deserialize, Serialize};
use smithay::{
    backend::renderer::{element::texture::TextureBuffer, gles::GlesTexture},
    desktop::Window,
    utils::{Logical, Point, Rectangle},
};
pub use transmutatio::{Animation, Curve, Motion, MotionConfig, Named};

#[cfg(feature = "animations")]
mod live;
#[cfg(not(feature = "animations"))]
#[path = "animation/off.rs"]
mod live;

pub use live::Animator;

/// Какой кажется окно в начале появления и в конце закрытия.
pub const ZOOM_FROM: f64 = 0.86;

/// Виды анимаций: окно едет на новое место, меняет размер, появляется,
/// закрывается; монитор сменяет стол, показывает стол поверх (спецстол)
/// или прячет.
pub const KINDS: [&str; 6] = ["move", "resize", "open", "close", "workspace", "overlay"];
/// Что можно поменять одному окну в `[[rules]]`.
pub const WINDOW_KINDS: [&str; 4] = ["move", "resize", "open", "close"];

/// Что за анимация, одной строкой: для `alchemist msg animations`.
#[cfg(feature = "ipc")]
pub fn about(kind: &str) -> &'static str {
    match kind {
        "move" => "окно едет на новое место",
        "resize" => "окно меняет размер",
        "open" => "окно появляется",
        "close" => "окно закрывается",
        "workspace" => "смена стола",
        "overlay" => "стол поверх стола появляется и прячется",
        _ => "общее для всех",
    }
}

/// Слои по имени: `default` и виды.
pub type Layers = BTreeMap<String, MotionConfig>;

/// `[animations]`: слои, как `motion` у Mercurius. Каждый следующий
/// главнее: `default` → вид → `default` окна из `[[rules]]` → его вид.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "kebab-case")]
pub struct AnimationConfig {
    /// Куда уезжает стол.
    pub workspace_slide: Slide,
    #[serde(flatten)]
    pub layers: Layers,
}

impl AnimationConfig {
    pub fn check(&self) -> Result<(), String> {
        check_layers(&self.layers, &KINDS, "[animations]")
    }

    /// Анимация вида `kind`; `window` — слои окна из правил.
    pub fn motion(&self, kind: &str, window: Option<&Layers>) -> Motion {
        if !cfg!(feature = "animations") {
            return Motion {
                enabled: false,
                ..base(kind)
            };
        }
        let names = ["default", kind];
        let mut layers: Vec<&MotionConfig> =
            names.iter().filter_map(|n| self.layers.get(*n)).collect();
        if let Some(window) = window {
            layers.extend(names.iter().filter_map(|n| window.get(*n)));
        }
        base(kind).with(layers)
    }
}

/// Слои только с известными именами, и каждый — в порядке.
pub fn check_layers(layers: &Layers, kinds: &[&str], what: &str) -> Result<(), String> {
    for (name, layer) in layers {
        if name != "default" && !kinds.contains(&name.as_str()) {
            return Err(format!(
                "{what}: анимации «{name}» нет; есть default, {}",
                kinds.join(", ")
            ));
        }
        layer.check().map_err(|e| format!("{what} {name}: {e}"))?;
    }
    Ok(())
}

/// Что задано, пока конфиг молчит: своя длительность у каждого вида. В
/// коде, а не во встроенном конфиге: своя таблица `[animations]` заменяет
/// встроенную целиком, и длительности не должны пропасть.
pub fn base(kind: &str) -> Motion {
    let ms = match kind {
        "move" | "resize" => 320,
        "open" => 280,
        "close" => 220,
        "workspace" => 380,
        _ => 260,
    };
    Motion {
        enabled: true,
        duration: Duration::from_millis(ms),
        // Cubic, а не quint: quint проходит три четверти пути за первые
        // кадры, и движение почти не видно.
        curve: Curve::Named(Named::EaseOutCubic),
        slowdown: 1.0,
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Slide {
    Horizontal,
    /// Столы — один над другим: лента scrolling уходит вбок, и смена стола
    /// с ней не путается.
    #[default]
    Vertical,
}

/// Картинка окна, снятая перед тем, как его не станет.
pub struct Snapshot {
    pub buffer: TextureBuffer<GlesTexture>,
    /// Где она была, в общих логических координатах.
    pub rect: Rectangle<i32, Logical>,
}

pub struct Closing {
    pub snapshot: Snapshot,
    #[cfg_attr(not(feature = "animations"), allow(dead_code))]
    pub workspace: usize,
    pub anim: Animation,
}

/// Монитор сменил стол: старый уезжает, новый въезжает следом.
pub struct Switch {
    /// Окна старого стола и где они стояли.
    pub leaving: Vec<(Window, Point<i32, Logical>)>,
    /// Окна, которые дополнение перенесло на новый стол, пока он сменялся
    /// (закреплённые): они не едут, а стоят на экране, где были.
    pub still: HashSet<WindowId>,
    /// Новый стол — дальше по номеру (1) или раньше (-1).
    pub direction: f64,
    pub vertical: bool,
    pub anim: Animation,
}

/// Стол поверх стола (спецстол) появляется или прячется: окна и
/// затемнение под ними тают вместе.
pub struct Veil {
    /// Стол поверх: его закрывающиеся окна тают и после того, как он спрятан.
    pub workspace: usize,
    /// Спрятанного стола окна и где они стояли; у появляющегося пусто: его
    /// окна на местах.
    pub leaving: Vec<(Window, Point<i32, Logical>)>,
    pub showing: bool,
    pub anim: Animation,
}

impl Veil {
    /// Насколько стол поверх виден: 0 — совсем, 1 — целиком.
    pub fn shown(&self, now: Duration) -> f64 {
        let p = self.anim.progress(now).clamp(0.0, 1.0);
        if self.showing { p } else { 1.0 - p }
    }
}

impl Switch {
    /// Сдвиг нового стола и старого, в долях размера монитора.
    pub fn shifts(&self, now: Duration) -> (f64, f64) {
        let p = self.anim.progress(now);
        (self.direction * (1.0 - p), -self.direction * p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_start_at_zero_and_end_at_one() {
        let curves = [
            Curve::Named(Named::Linear),
            Curve::Named(Named::EaseOutCubic),
            Curve::Named(Named::EaseOutQuint),
            Curve::Named(Named::EaseOutExpo),
            Curve::Bezier([0.25, 0.1, 0.25, 1.0]),
        ];
        for curve in curves {
            assert!(curve.at(0.0).abs() < 1e-6, "{curve:?}");
            assert!((curve.at(1.0) - 1.0).abs() < 1e-6, "{curve:?}");
            assert!(curve.at(0.5) >= 0.5, "{curve:?} не ускоряется к концу");
        }
        // Безье с y больше 1 проскакивает цель.
        let overshoot = Curve::Bezier([0.05, 0.9, 0.1, 1.05]);
        assert!((1..100).any(|i| overshoot.at(i as f64 / 100.0) > 1.0));
        // Линейная Безье — та же прямая.
        let line = Curve::Bezier([0.0, 0.0, 1.0, 1.0]);
        assert!((line.at(0.3) - 0.3).abs() < 1e-6);
    }

    #[test]
    fn config_checks() {
        assert!(AnimationConfig::default().check().is_ok());
        let bad = |text: &str| {
            let config: AnimationConfig = toml::from_str(text).unwrap();
            config.check().is_err()
        };
        assert!(bad("[default]\ncurve = [1.5, 0.0, 0.5, 1.0]\n"));
        assert!(bad("[move]\nslowdown = 0.0\n"));
        assert!(bad("[wobble]\nduration = 10\n"));
        assert!(toml::from_str::<AnimationConfig>("[open]\nduratoin = 10\n").is_err());
    }
}
