//! Экран блокировки появляется «построением» (`mercurius::construct`): весь
//! экран — один виджет, поэтому время и линии он считает сам. Без фичи
//! `construct` всё видно сразу, а появление — обычное (`lock.enter`).

use std::time::Duration;

use mercurius::{paint::Painter, theme::Theme};
use vello_cpu::kurbo::{Point, Rect};

#[cfg(feature = "construct")]
use mercurius::construct::{Plan, Timing};

/// Внутренний круг обводят с этой доли пути линий, внешние — чуть раньше.
#[cfg(feature = "construct")]
const RING: f64 = 0.25;

/// Построение, одно на все мониторы.
#[derive(Clone, Debug, Default)]
pub struct Build {
    #[cfg(feature = "construct")]
    run: Option<(Timing, Duration)>,
}

impl Build {
    /// Начать в `now`, если так в теме. `false` — появляться обычно.
    #[cfg(feature = "construct")]
    pub fn start(&mut self, theme: &Theme, now: Duration) -> bool {
        self.run = Timing::new(theme, "lock").map(|t| (t, now));
        self.run.is_some()
    }

    #[cfg(not(feature = "construct"))]
    pub fn start(&mut self, _: &Theme, _: Duration) -> bool {
        false
    }

    /// Начали вводить пароль: всё видно сразу, линии стираются.
    pub fn hurry(&mut self, now: Duration) {
        #[cfg(feature = "construct")]
        if let Some((timing, start)) = &mut self.run {
            *start = (*start).min(now.saturating_sub(timing.settled()));
        }
        #[cfg(not(feature = "construct"))]
        let _ = now;
    }

    /// Ещё идёт; кончилось — забыть.
    pub fn moving(&mut self, now: Duration) -> bool {
        #[cfg(feature = "construct")]
        {
            let over = |(t, start): &(Timing, Duration)| now.saturating_sub(*start) >= t.length();
            if self.run.as_ref().is_some_and(over) {
                self.run = None;
            }
            self.run.is_some()
        }
        #[cfg(not(feature = "construct"))]
        {
            let _ = now;
            false
        }
    }

    /// Кадр: линии от знака `origin` к опорам и к кругам `rings` с
    /// серединой в `center`.
    #[cfg(feature = "construct")]
    pub fn frame(
        &self,
        now: Duration,
        origin: Point,
        area: Rect,
        supports: &[Rect],
        center: Point,
        rings: &[f64],
    ) -> Frame {
        let run = self.run.as_ref().map(|(timing, start)| {
            let mut plan = Plan::new(origin, area, supports);
            for (i, r) in rings.iter().enumerate() {
                plan.circle(center, *r, RING - 0.05 * i as f64, 1.0);
            }
            (timing.clone(), plan, now.saturating_sub(*start))
        });
        Frame { run }
    }

    #[cfg(not(feature = "construct"))]
    pub fn frame(&self, _: Duration, _: Point, _: Rect, _: &[Rect], _: Point, _: &[f64]) -> Frame {
        Frame {}
    }
}

/// Сколько чего видно в этом кадре.
pub struct Frame {
    #[cfg(feature = "construct")]
    run: Option<(Timing, Plan, Duration)>,
}

#[cfg(feature = "construct")]
impl Frame {
    /// Часть вокруг точки `at`.
    pub fn part(&self, at: Point) -> f64 {
        (self.run.as_ref()).map_or(1.0, |(timing, plan, t)| timing.item(*t, plan.at(at)))
    }

    /// Знак дня: насколько проявился и на сколько ещё не довёрнут.
    pub fn sign(&self) -> (f64, f64) {
        (self.run.as_ref()).map_or((1.0, 0.0), |(timing, _, t)| {
            ((timing.sign(*t) * 2.0).min(1.0), timing.turn(*t))
        })
    }

    /// Какая доля круга обведена.
    pub fn ring(&self) -> f64 {
        (self.run.as_ref()).map_or(1.0, |(timing, _, t)| {
            // Сам круг — не раньше линии, что его обводит.
            ((timing.travel(*t) - RING) / (1.0 - RING)).max(0.0)
        })
    }

    pub fn paint_lines(&self, painter: &mut Painter) {
        if let Some((timing, plan, t)) = &self.run {
            timing.paint_lines(painter, plan, *t);
        }
    }
}

#[cfg(not(feature = "construct"))]
impl Frame {
    pub fn part(&self, _: Point) -> f64 {
        1.0
    }
    pub fn sign(&self) -> (f64, f64) {
        (1.0, 0.0)
    }
    pub fn ring(&self) -> f64 {
        1.0
    }
    pub fn paint_lines(&self, _: &mut Painter) {}
}
