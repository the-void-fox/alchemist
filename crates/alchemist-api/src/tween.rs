//! Плавный переход для видов: дополнение само считает, что показать в
//! этом кадре, и говорит ядру `View::animating`, пока переход не кончился.

use std::time::{Duration, Instant};

/// Плавный переход от одного числа к другому: быстро в начале, мягко в
/// конце. Длительность 0 — сразу.
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    pub from: f64,
    pub to: f64,
    pub start: Instant,
    pub duration: Duration,
}

impl Tween {
    pub fn still(value: f64, now: Instant) -> Self {
        Self {
            from: value,
            to: value,
            start: now,
            duration: Duration::ZERO,
        }
    }

    pub fn progress(&self, now: Instant) -> f64 {
        if self.duration.is_zero() {
            return 1.0;
        }
        (now.saturating_duration_since(self.start).as_secs_f64() / self.duration.as_secs_f64())
            .clamp(0.0, 1.0)
    }

    pub fn value(&self, now: Instant) -> f64 {
        // Быстро в начале, мягко в конце.
        let p = 1.0 - (1.0 - self.progress(now)).powi(3);
        self.from + (self.to - self.from) * p
    }

    pub fn done(&self, now: Instant) -> bool {
        self.progress(now) >= 1.0
    }

    /// Ехать к `to` от того, где сейчас.
    pub fn retarget(&mut self, to: f64, now: Instant, duration: Duration) {
        if to != self.to {
            *self = Self {
                from: self.value(now),
                to,
                start: now,
                duration,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tween_ends_where_it_was_sent() {
        let now = Instant::now();
        let mut t = Tween::still(0.0, now);
        t.retarget(1.0, now, Duration::from_millis(100));
        assert_eq!(t.value(now), 0.0);
        assert!(!t.done(now));
        let later = now + Duration::from_millis(100);
        assert_eq!(t.value(later), 1.0);
        assert!(t.done(later));
    }
}
