//! Анимации: кривые, время и то, что сейчас движется.
//!
//! Раскладка всегда ставит окна сразу на место — по нему считаются клики и
//! фокус. Анимация меняет только картинку: пока она идёт, окно рисуется со
//! сдвигом, прозрачностью или масштабом, и каждый кадр сдвиг меньше. Кончились
//! анимации — кончились и лишние кадры.

use std::{collections::HashMap, time::Duration};

use alchemist_api::WindowId;
use serde::Deserialize;
use smithay::{
    backend::renderer::{element::texture::TextureBuffer, gles::GlesTexture},
    desktop::Window,
    utils::{Logical, Point, Rectangle},
};

/// Какой кажется окно в начале появления и в конце закрытия.
pub const ZOOM_FROM: f64 = 0.92;

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct AnimationConfig {
    pub enabled: bool,
    pub curve: Curve,
    /// Миллисекунды; 0 — без этой анимации.
    pub windows: u64,
    pub workspaces: u64,
    pub open: u64,
    pub close: u64,
    pub workspace_slide: Slide,
    /// Во сколько раз замедлить всё: разглядеть и настроить.
    pub slowdown: f64,
}

impl Default for AnimationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            curve: Curve::Named(Named::EaseOutQuint),
            windows: 250,
            workspaces: 300,
            open: 200,
            close: 180,
            workspace_slide: Slide::Horizontal,
            slowdown: 1.0,
        }
    }
}

impl AnimationConfig {
    pub fn check(&self) -> Result<(), String> {
        if !(0.05..=20.0).contains(&self.slowdown) {
            return Err(format!(
                "[animations] slowdown = {}: нужно от 0.05 до 20",
                self.slowdown
            ));
        }
        if let Curve::Bezier([x1, _, x2, _]) = self.curve
            && !((0.0..=1.0).contains(&x1) && (0.0..=1.0).contains(&x2))
        {
            return Err(format!(
                "[animations] curve: x1 = {x1} и x2 = {x2} должны быть от 0 до 1"
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Slide {
    #[default]
    Horizontal,
    Vertical,
}

/// Как идёт время анимации: имя или кубическая Безье `[x1, y1, x2, y2]`, как
/// в CSS и Hyprland. y больше 1 — окно проскакивает цель и возвращается.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Curve {
    Named(Named),
    Bezier([f64; 4]),
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Named {
    Linear,
    EaseOutCubic,
    EaseOutQuint,
    EaseOutExpo,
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
}

#[derive(Clone, Copy, Debug)]
pub struct Animation {
    start: Duration,
    duration: Duration,
    curve: Curve,
}

impl Animation {
    /// Доля пути по кривой к моменту `now`.
    pub fn progress(&self, now: Duration) -> f64 {
        let t = now.saturating_sub(self.start).as_secs_f64() / self.duration.as_secs_f64();
        self.curve.at(t)
    }

    pub fn done(&self, now: Duration) -> bool {
        now >= self.start + self.duration
    }
}

/// Окно едет на новое место: рисуется со сдвигом `from`, сдвиг тает до нуля.
#[derive(Clone, Copy, Debug)]
struct Move {
    from: (f64, f64),
    anim: Animation,
}

/// Картинка окна, снятая перед тем, как его не станет.
pub struct Snapshot {
    pub buffer: TextureBuffer<GlesTexture>,
    /// Где она была, в общих логических координатах.
    pub rect: Rectangle<i32, Logical>,
}

pub struct Closing {
    pub snapshot: Snapshot,
    pub workspace: usize,
    pub anim: Animation,
}

/// Монитор сменил стол: старый уезжает, новый въезжает следом.
pub struct Switch {
    /// Окна старого стола и где они стояли.
    pub leaving: Vec<(Window, Point<i32, Logical>)>,
    /// Новый стол — дальше по номеру (1) или раньше (-1).
    pub direction: f64,
    pub vertical: bool,
    pub anim: Animation,
}

impl Switch {
    /// Сдвиг нового стола и старого, в долях размера монитора.
    pub fn shifts(&self, now: Duration) -> (f64, f64) {
        let p = self.anim.progress(now);
        (self.direction * (1.0 - p), -self.direction * p)
    }
}

#[derive(Default)]
pub struct Animator {
    pub config: AnimationConfig,
    moves: HashMap<WindowId, Move>,
    /// Где макет поставил окно в прошлый раз.
    placed: HashMap<WindowId, (f64, f64)>,
    opening: HashMap<WindowId, Animation>,
    pub closing: Vec<Closing>,
    /// По имени монитора.
    pub switches: HashMap<String, Switch>,
    /// Снимки окон, которые убрали картинку, но ещё не закрылись.
    pub snapshots: HashMap<WindowId, Snapshot>,
}

impl Animator {
    pub fn new(config: AnimationConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    fn animation(&self, ms: u64, now: Duration) -> Option<Animation> {
        if !self.config.enabled || ms == 0 {
            return None;
        }
        Some(Animation {
            start: now,
            duration: Duration::from_secs_f64(ms as f64 / 1000.0 * self.config.slowdown),
            curve: self.config.curve,
        })
    }

    /// Макет поставил окно в `to`. Окно было на экране и стояло в другом
    /// месте — оно туда поедет.
    pub fn place(&mut self, id: WindowId, to: (f64, f64), shown: bool, now: Duration) {
        match self.placed.insert(id, to) {
            Some(from) if shown && from != to => self.moved(id, from, to, now),
            _ if !shown => {
                self.moves.remove(&id);
            }
            _ => {}
        }
    }

    /// Окно переставили с `old` на `new`. Если оно ещё ехало, новая анимация
    /// начинается оттуда, где его видно сейчас, — без рывка.
    pub fn moved(&mut self, id: WindowId, old: (f64, f64), new: (f64, f64), now: Duration) {
        let (dx, dy) = self.offset(id, now);
        let from = (old.0 + dx - new.0, old.1 + dy - new.1);
        match self.animation(self.config.windows, now) {
            Some(anim) if from.0.abs() >= 0.5 || from.1.abs() >= 0.5 => {
                self.moves.insert(id, Move { from, anim });
            }
            _ => {
                self.moves.remove(&id);
            }
        }
    }

    /// Окно поставить сразу, без анимации: его тащат мышью.
    pub fn stop_move(&mut self, id: WindowId) {
        self.moves.remove(&id);
    }

    /// Насколько окно сейчас сдвинуто от своего места.
    pub fn offset(&self, id: WindowId, now: Duration) -> (f64, f64) {
        self.moves.get(&id).map_or((0.0, 0.0), |m| {
            let left = 1.0 - m.anim.progress(now);
            (m.from.0 * left, m.from.1 * left)
        })
    }

    pub fn opened(&mut self, id: WindowId, now: Duration) {
        if let Some(anim) = self.animation(self.config.open, now) {
            self.opening.insert(id, anim);
        }
    }

    /// Окно появляется: доля пути, `None` — уже на месте.
    pub fn opening(&self, id: WindowId, now: Duration) -> Option<f64> {
        self.opening.get(&id).map(|a| a.progress(now))
    }

    /// Нужны ли снимки закрывающихся окон.
    pub fn wants_close(&self) -> bool {
        self.config.enabled && self.config.close > 0
    }

    pub fn closed(&mut self, snapshot: Snapshot, workspace: usize, now: Duration) {
        if let Some(anim) = self.animation(self.config.close, now) {
            self.closing.push(Closing {
                snapshot,
                workspace,
                anim,
            });
        }
    }

    pub fn switched(
        &mut self,
        monitor: &str,
        leaving: Vec<(Window, Point<i32, Logical>)>,
        direction: f64,
        now: Duration,
    ) {
        match self.animation(self.config.workspaces, now) {
            Some(anim) => {
                let vertical = self.config.workspace_slide == Slide::Vertical;
                self.switches.insert(
                    monitor.to_owned(),
                    Switch {
                        leaving,
                        direction,
                        vertical,
                        anim,
                    },
                );
            }
            None => {
                self.switches.remove(monitor);
            }
        }
    }

    /// Окна больше нет: всё, что о нём помнили, — не нужно.
    pub fn forget(&mut self, id: WindowId) {
        self.moves.remove(&id);
        self.placed.remove(&id);
        self.opening.remove(&id);
        self.snapshots.remove(&id);
    }

    /// Убрать закончившиеся анимации.
    pub fn prune(&mut self, now: Duration) {
        self.moves.retain(|_, m| !m.anim.done(now));
        self.opening.retain(|_, a| !a.done(now));
        self.closing.retain(|c| !c.anim.done(now));
        self.switches.retain(|_, s| !s.anim.done(now));
    }

    /// Что-то ещё движется: нужен следующий кадр.
    pub fn active(&self) -> bool {
        !(self.moves.is_empty()
            && self.opening.is_empty()
            && self.closing.is_empty()
            && self.switches.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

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
    fn move_fades_to_target_and_retargets_without_jump() {
        let mut a = Animator::new(AnimationConfig {
            curve: Curve::Named(Named::Linear),
            windows: 100,
            ..AnimationConfig::default()
        });
        let id = WindowId(1);
        a.moved(id, (100.0, 0.0), (0.0, 0.0), Duration::ZERO);
        assert_eq!(a.offset(id, Duration::ZERO), (100.0, 0.0));
        assert_eq!(a.offset(id, 50 * MS), (50.0, 0.0));
        // На полпути окно отправили дальше: на экране оно там же, где было.
        a.moved(id, (0.0, 0.0), (-200.0, 0.0), 50 * MS);
        assert_eq!(a.offset(id, 50 * MS), (250.0, 0.0));
        a.prune(150 * MS);
        assert!(!a.active());
        assert_eq!(a.offset(id, 150 * MS), (0.0, 0.0));
    }

    #[test]
    fn only_shown_windows_that_moved_are_animated() {
        let mut a = Animator::new(AnimationConfig::default());
        let id = WindowId(1);
        // Первая раскладка и окно, которого не было на экране, — сразу на месте.
        a.place(id, (0.0, 0.0), false, Duration::ZERO);
        a.place(id, (100.0, 0.0), false, Duration::ZERO);
        assert!(!a.active());
        // Макет не двигал окно — анимации нет.
        a.place(id, (100.0, 0.0), true, Duration::ZERO);
        assert!(!a.active());
        a.place(id, (300.0, 0.0), true, Duration::ZERO);
        assert_eq!(a.offset(id, Duration::ZERO), (-200.0, 0.0));
    }

    #[test]
    fn disabled_or_zero_means_instant() {
        let mut a = Animator::new(AnimationConfig {
            enabled: false,
            ..AnimationConfig::default()
        });
        a.moved(WindowId(1), (100.0, 0.0), (0.0, 0.0), Duration::ZERO);
        a.opened(WindowId(1), Duration::ZERO);
        assert!(!a.active());

        let mut a = Animator::new(AnimationConfig {
            open: 0,
            slowdown: 2.0,
            ..AnimationConfig::default()
        });
        a.opened(WindowId(1), Duration::ZERO);
        assert!(!a.active());
        a.moved(WindowId(1), (100.0, 0.0), (0.0, 0.0), Duration::ZERO);
        // slowdown = 2: 250 мс идут 500.
        a.prune(400 * MS);
        assert!(a.active());
        a.prune(500 * MS);
        assert!(!a.active());
    }

    #[test]
    fn config_checks() {
        assert!(AnimationConfig::default().check().is_ok());
        let bad = AnimationConfig {
            curve: Curve::Bezier([1.5, 0.0, 0.5, 1.0]),
            ..AnimationConfig::default()
        };
        assert!(bad.check().is_err());
        let bad = AnimationConfig {
            slowdown: 0.0,
            ..AnimationConfig::default()
        };
        assert!(bad.check().is_err());
    }
}
