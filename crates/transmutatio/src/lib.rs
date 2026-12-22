//! Transmutatio — анимации для Alchemist и Mercurius: кривые, время и слои
//! настроек.
//!
//! Любую анимацию можно выключить или поменять: целиком, для вида
//! («все кнопки», «окна при открытии») и для одного виджета или окна.
//! Настройки идут слоями: каждый следующий слой меняет только то, что в нём
//! задано, остальное берёт у предыдущего.
//!
//! ```
//! use transmutatio::{Motion, MotionConfig};
//!
//! let all: MotionConfig = toml::from_str("duration = 200").unwrap();
//! let buttons: MotionConfig = toml::from_str("curve = \"linear\"").unwrap();
//! let this_one: MotionConfig = toml::from_str("enabled = false").unwrap();
//!
//! let motion = Motion::default().with([&all, &buttons, &this_one]);
//! assert!(motion.start(std::time::Duration::ZERO).is_none());
//! ```

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Как идёт время анимации: имя или кубическая Безье `[x1, y1, x2, y2]`, как
/// в CSS и Hyprland. y больше 1 — проскакивает цель и возвращается.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum Curve {
    Named(Named),
    Bezier([f64; 4]),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Named {
    Linear,
    EaseOutCubic,
    EaseOutQuint,
    EaseOutExpo,
    EaseInOutCubic,
}

impl Default for Curve {
    fn default() -> Self {
        Self::Named(Named::EaseOutCubic)
    }
}

impl Curve {
    /// Доля пути к моменту `t` (оба — от 0 до 1; доля может выйти за 1).
    pub fn at(self, t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Named(Named::Linear) => t,
            Self::Named(Named::EaseOutCubic) => 1.0 - (1.0 - t).powi(3),
            Self::Named(Named::EaseOutQuint) => 1.0 - (1.0 - t).powi(5),
            Self::Named(Named::EaseOutExpo) if t >= 1.0 => 1.0,
            Self::Named(Named::EaseOutExpo) => 1.0 - 2f64.powf(-10.0 * t),
            Self::Named(Named::EaseInOutCubic) if t < 0.5 => 4.0 * t.powi(3),
            Self::Named(Named::EaseInOutCubic) => 1.0 - (-2.0 * t + 2.0).powi(3) / 2.0,
            Self::Bezier([x1, y1, x2, y2]) => {
                let bezier = |a: f64, b: f64, s: f64| {
                    3.0 * (1.0 - s).powi(2) * s * a + 3.0 * (1.0 - s) * s * s * b + s.powi(3)
                };
                // x(s) растёт при x1, x2 в [0, 1]: ищем s делением пополам.
                let (mut lo, mut hi) = (0.0, 1.0);
                for _ in 0..40 {
                    let mid = (lo + hi) / 2.0;
                    if bezier(x1, x2, mid) < t {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                bezier(y1, y2, (lo + hi) / 2.0)
            }
        }
    }

    /// У Безье x1 и x2 — от 0 до 1, иначе время идёт назад.
    pub fn check(&self) -> Result<(), String> {
        match *self {
            Self::Bezier([x1, _, x2, _])
                if !((0.0..=1.0).contains(&x1) && (0.0..=1.0).contains(&x2)) =>
            {
                Err(format!(
                    "кривая: x1 = {x1} и x2 = {x2} должны быть от 0 до 1"
                ))
            }
            _ => Ok(()),
        }
    }
}

/// Один слой настроек анимации, как в конфиге. Не заданное — от слоя выше.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct MotionConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Миллисекунды; 0 — без анимации.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curve: Option<Curve>,
    /// Во сколько раз замедлить: разглядеть и настроить.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slowdown: Option<f64>,
}

impl MotionConfig {
    /// Заданное в `over` — поверх своего: так складываются слои из
    /// нескольких мест (правила окон, слои конфига).
    pub fn merge(&mut self, over: &MotionConfig) {
        if over.enabled.is_some() {
            self.enabled = over.enabled;
        }
        if over.duration.is_some() {
            self.duration = over.duration;
        }
        if over.curve.is_some() {
            self.curve = over.curve;
        }
        if over.slowdown.is_some() {
            self.slowdown = over.slowdown;
        }
    }

    pub fn check(&self) -> Result<(), String> {
        if let Some(curve) = &self.curve {
            curve.check()?;
        }
        if let Some(s) = self.slowdown
            && !(0.05..=20.0).contains(&s)
        {
            return Err(format!("slowdown = {s}: нужно от 0.05 до 20"));
        }
        Ok(())
    }
}

impl From<Motion> for MotionConfig {
    /// Слой, где задано всё: отдать собранную анимацию другой программе.
    fn from(motion: Motion) -> Self {
        Self {
            enabled: Some(motion.enabled),
            duration: Some(motion.duration.as_millis() as u64),
            curve: Some(motion.curve),
            slowdown: Some(motion.slowdown),
        }
    }
}

/// Анимация, собранная из всех слоев.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    pub enabled: bool,
    pub duration: Duration,
    pub curve: Curve,
    pub slowdown: f64,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            enabled: true,
            duration: Duration::from_millis(150),
            curve: Curve::default(),
            slowdown: 1.0,
        }
    }
}

impl Motion {
    /// Наложить слой: заданное в нём заменяет своё.
    pub fn apply(mut self, layer: &MotionConfig) -> Self {
        if let Some(enabled) = layer.enabled {
            self.enabled = enabled;
        }
        if let Some(ms) = layer.duration {
            self.duration = Duration::from_millis(ms);
        }
        if let Some(curve) = layer.curve {
            self.curve = curve;
        }
        if let Some(slowdown) = layer.slowdown {
            self.slowdown = slowdown;
        }
        self
    }

    /// Наложить слои по порядку: от общего к частному.
    pub fn with<'a>(self, layers: impl IntoIterator<Item = &'a MotionConfig>) -> Self {
        layers.into_iter().fold(self, Self::apply)
    }

    /// Сколько идёт на самом деле, с замедлением; ноль — не идёт вовсе.
    pub fn length(&self) -> Duration {
        if self.enabled {
            self.duration.mul_f64(self.slowdown)
        } else {
            Duration::ZERO
        }
    }

    /// Начать в момент `now`. `None` — анимация выключена: сразу конец.
    pub fn start(&self, now: Duration) -> Option<Animation> {
        let duration = self.length();
        (!duration.is_zero()).then_some(Animation {
            start: now,
            duration,
            curve: self.curve,
        })
    }
}

/// Идущая анимация: от начала до конца по кривой.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Animation {
    start: Duration,
    duration: Duration,
    curve: Curve,
}

impl Animation {
    pub fn new(start: Duration, duration: Duration, curve: Curve) -> Self {
        Self {
            start,
            duration,
            curve,
        }
    }

    /// Доля пути по кривой к моменту `now`.
    pub fn progress(&self, now: Duration) -> f64 {
        if self.duration.is_zero() {
            return 1.0;
        }
        let t = now.saturating_sub(self.start).as_secs_f64() / self.duration.as_secs_f64();
        self.curve.at(t)
    }

    pub fn done(&self, now: Duration) -> bool {
        now >= self.start + self.duration
    }
}

/// Число, которое плавно идёт к цели: подсветка, положение, прозрачность.
/// Новая цель посреди пути — едет к ней с того места, где сейчас.
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    from: f64,
    to: f64,
    anim: Option<Animation>,
}

impl Tween {
    pub fn new(value: f64) -> Self {
        Self {
            from: value,
            to: value,
            anim: None,
        }
    }

    pub fn value(&self, now: Duration) -> f64 {
        match &self.anim {
            Some(anim) => self.from + (self.to - self.from) * anim.progress(now),
            None => self.to,
        }
    }

    pub fn target(&self) -> f64 {
        self.to
    }

    /// Ехать к `to`. Выключенная анимация — сразу там.
    pub fn go(&mut self, to: f64, motion: &Motion, now: Duration) {
        if to == self.to {
            return;
        }
        self.from = self.value(now);
        self.to = to;
        self.anim = motion.start(now);
    }

    /// Ещё едет: нужен следующий кадр.
    pub fn moving(&mut self, now: Duration) -> bool {
        if self.anim.is_some_and(|a| a.done(now)) {
            self.anim = None;
        }
        self.anim.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn curves_start_at_zero_and_end_at_one() {
        for curve in [
            Curve::Named(Named::Linear),
            Curve::Named(Named::EaseOutCubic),
            Curve::Named(Named::EaseOutQuint),
            Curve::Named(Named::EaseOutExpo),
            Curve::Named(Named::EaseInOutCubic),
            Curve::Bezier([0.25, 0.1, 0.25, 1.0]),
        ] {
            assert!(curve.at(0.0).abs() < 1e-6, "{curve:?}");
            assert!((curve.at(1.0) - 1.0).abs() < 1e-6, "{curve:?}");
        }
        assert!(Curve::Bezier([1.5, 0.0, 0.5, 1.0]).check().is_err());
    }

    #[test]
    fn layers_override_only_what_they_set() {
        let all = MotionConfig {
            duration: Some(300),
            ..Default::default()
        };
        let one = MotionConfig {
            curve: Some(Curve::Named(Named::Linear)),
            ..Default::default()
        };
        let m = Motion::default().with([&all, &one]);
        assert_eq!(m.duration, 300 * MS);
        assert_eq!(m.curve, Curve::Named(Named::Linear));
        assert!(m.enabled);

        let off = MotionConfig {
            enabled: Some(false),
            ..Default::default()
        };
        assert!(Motion::default().with([&all, &off]).start(MS).is_none());
        let zero = MotionConfig {
            duration: Some(0),
            ..Default::default()
        };
        assert!(Motion::default().with([&zero]).start(MS).is_none());

        let mut merged = all.clone();
        merged.merge(&one);
        merged.merge(&off);
        assert_eq!(merged.duration, Some(300));
        assert_eq!(merged.curve, one.curve);
        assert_eq!(merged.enabled, Some(false));
    }

    #[test]
    fn config_parses() {
        let c: MotionConfig =
            toml::from_str("enabled = true\nduration = 120\ncurve = [0.2, 0.0, 0.0, 1.0]\n")
                .unwrap();
        assert_eq!(c.curve, Some(Curve::Bezier([0.2, 0.0, 0.0, 1.0])));
        assert!(toml::from_str::<MotionConfig>("durration = 1\n").is_err());
        let c: MotionConfig = toml::from_str("slowdown = 100.0\n").unwrap();
        assert!(c.check().is_err());
    }

    #[test]
    fn tween_retargets_from_where_it_is() {
        let m = Motion {
            curve: Curve::Named(Named::Linear),
            duration: 100 * MS,
            ..Motion::default()
        };
        let mut t = Tween::new(0.0);
        t.go(1.0, &m, Duration::ZERO);
        assert!((t.value(50 * MS) - 0.5).abs() < 1e-9);
        t.go(0.0, &m, 50 * MS);
        assert!((t.value(50 * MS) - 0.5).abs() < 1e-9);
        assert!((t.value(150 * MS)).abs() < 1e-9);
        assert!(!t.moving(200 * MS));

        let off = Motion {
            enabled: false,
            ..m
        };
        t.go(1.0, &off, 300 * MS);
        assert_eq!(t.value(300 * MS), 1.0);
    }
}

/// Пример из README — тоже тест: не устареет молча.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
