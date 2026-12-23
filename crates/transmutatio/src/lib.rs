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

/// Как идёт время анимации: имя, кубическая Безье `[x1, y1, x2, y2]`, как
/// в CSS и Hyprland (y больше 1 — проскакивает цель и возвращается), или
/// пружина `{ spring = 0.6 }`.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(untagged)]
pub enum Curve {
    Named(Named),
    Bezier([f64; 4]),
    Spring(Spring),
}

/// Пружина: за время анимации успокаивается и встаёт на место.
///
/// `spring` — затухание: 1 — приходит без проскока, меньше — проскакивает
/// цель и качается, тем дольше, чем меньше. Сменили цель на ходу
/// ([`Tween::go`]) — скорость не теряется, поэтому движение без излома.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Spring {
    pub spring: f64,
}

impl Spring {
    /// Мягче этого она за своё время уже не успокоится на глаз.
    pub const SOFTEST: f64 = 0.2;
    /// Как быстро гаснет размах: к концу остаётся e⁻⁶, четверть процента.
    const DECAY: f64 = 6.0;

    /// Доля пути к моменту `t` (0–1), если в начале уже была скорость
    /// `velocity` (путей за всё время анимации).
    fn at(self, t: f64, velocity: f64) -> f64 {
        let damping = self.spring.clamp(Self::SOFTEST, 1.0);
        let sway = Self::DECAY * (1.0 / (damping * damping) - 1.0).sqrt();
        let left = |t: f64| {
            // sin(sway·t) / sway, и для sway = 0 тоже.
            let swing = if sway < 1e-6 {
                t
            } else {
                (sway * t).sin() / sway
            };
            (-Self::DECAY * t).exp() * ((sway * t).cos() + (Self::DECAY - velocity) * swing)
        };
        // Остаток к концу убирается по ходу: последний кадр — ровно на месте.
        1.0 - left(t) + left(1.0) * t
    }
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
            Self::Spring(spring) => spring.at(t, 0.0),
        }
    }

    /// У Безье x1 и x2 — от 0 до 1, иначе время идёт назад; пружина — от
    /// 0.2 до 1.
    pub fn check(&self) -> Result<(), String> {
        match *self {
            Self::Bezier([x1, _, x2, _])
                if !((0.0..=1.0).contains(&x1) && (0.0..=1.0).contains(&x2)) =>
            {
                Err(format!(
                    "кривая: x1 = {x1} и x2 = {x2} должны быть от 0 до 1"
                ))
            }
            Self::Spring(Spring { spring }) if !(Spring::SOFTEST..=1.0).contains(&spring) => {
                Err(format!(
                    "кривая: spring = {spring}: нужно от {} (качается) до 1 (без проскока)",
                    Spring::SOFTEST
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
            velocity: 0.0,
        })
    }
}

/// Идущая анимация: от начала до конца по кривой.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Animation {
    start: Duration,
    duration: Duration,
    curve: Curve,
    /// Скорость в начале, путей за всё время: её помнит только пружина.
    velocity: f64,
}

impl Animation {
    pub fn new(start: Duration, duration: Duration, curve: Curve) -> Self {
        Self {
            start,
            duration,
            curve,
            velocity: 0.0,
        }
    }

    /// Уже в пути: `velocity` — путей в секунду. Кривые её не знают и
    /// начинают по-своему, пружина подхватывает.
    pub fn moving_at(mut self, velocity: f64) -> Self {
        self.velocity = velocity * self.duration.as_secs_f64();
        self
    }

    /// Доля пути по кривой к моменту `now`.
    pub fn progress(&self, now: Duration) -> f64 {
        if self.duration.is_zero() {
            return 1.0;
        }
        let t = now.saturating_sub(self.start).as_secs_f64() / self.duration.as_secs_f64();
        match self.curve {
            Curve::Spring(spring) => spring.at(t.min(1.0), self.velocity),
            curve => curve.at(t),
        }
    }

    /// Скорость к моменту `now`, путей в секунду.
    pub fn velocity(&self, now: Duration) -> f64 {
        const STEP: Duration = Duration::from_millis(1);
        if now <= self.start || self.done(now) {
            return 0.0;
        }
        let was = now.saturating_sub(STEP).max(self.start);
        (self.progress(now) - self.progress(was)) / (now - was).as_secs_f64()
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
        let speed = (self.anim).map_or(0.0, |a| a.velocity(now) * (self.to - self.from));
        self.from = self.value(now);
        self.to = to;
        let path = to - self.from;
        self.anim = motion.start(now).map(|anim| {
            if path.abs() > 1e-9 {
                anim.moving_at(speed / path)
            } else {
                anim
            }
        });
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
            Curve::Spring(Spring { spring: 0.2 }),
            Curve::Spring(Spring { spring: 0.6 }),
            Curve::Spring(Spring { spring: 1.0 }),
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
    fn spring_overshoots_only_when_soft_and_settles() {
        let peak = |spring| {
            let curve = Curve::Spring(Spring { spring });
            (0..=200)
                .map(|i| curve.at(f64::from(i) / 200.0))
                .fold(0.0, f64::max)
        };
        assert!(peak(1.0) <= 1.0 + 1e-9, "{}", peak(1.0));
        // Чем мягче, тем дальше проскок.
        assert!(peak(0.7) > 1.02 && peak(0.4) > peak(0.7));
        assert!(peak(0.2) < 1.6);
        // К концу размах не видно: на пути в 1000 точек — в пределах трёх.
        for spring in [0.2, 0.5, 1.0] {
            let near = Curve::Spring(Spring { spring }).at(0.98);
            assert!((near - 1.0).abs() < 0.004, "{spring}: {near}");
        }
    }

    #[test]
    fn spring_parses_and_checks() {
        let c: MotionConfig = toml::from_str("curve = { spring = 0.55 }").unwrap();
        assert_eq!(c.curve, Some(Curve::Spring(Spring { spring: 0.55 })));
        assert!(c.check().is_ok());
        let whole: MotionConfig = toml::from_str("curve = { spring = 1 }").unwrap();
        assert!(whole.check().is_ok());
        for bad in ["0.0", "1.5", "nan"] {
            let c: MotionConfig = toml::from_str(&format!("curve = {{ spring = {bad} }}")).unwrap();
            assert!(c.check().is_err(), "{bad}");
        }
        assert!(toml::from_str::<MotionConfig>("curve = { sprong = 0.5 }").is_err());
    }

    #[test]
    fn spring_keeps_its_speed_when_retargeted() {
        let speed = |t: &Tween, at: Duration| {
            (t.value(at + MS / 10) - t.value(at)) / (MS / 10).as_secs_f64()
        };
        let m = Motion {
            curve: Curve::Spring(Spring { spring: 0.6 }),
            duration: 400 * MS,
            ..Motion::default()
        };
        // Дальше в ту же сторону и обратно.
        for to in [3.0, -1.0] {
            let mut t = Tween::new(0.0);
            t.go(1.0, &m, Duration::ZERO);
            let at = 60 * MS;
            let (place, before) = (t.value(at), speed(&t, at));
            t.go(to, &m, at);
            assert!((t.value(at) - place).abs() < 1e-9);
            let after = speed(&t, at);
            assert!((after - before).abs() < before * 0.05, "{before} → {after}");
            assert!((t.value(at + 400 * MS) - to).abs() < 1e-9);
        }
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
