//! Знак дня: планета дня недели и её металл, как в старых календарях —
//! понедельник Луны, вторник Марса… Рисуется так же, как знак вещества на
//! обоях (`crate::sign`).

use crate::sign::SignKind;

/// Планета дня и что о ней написать.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Day {
    pub sign: SignKind,
    /// Чей день, в родительном падеже: «день Марса».
    pub whose: &'static str,
    pub metal: &'static str,
}

impl Day {
    /// По дню недели: 0 — воскресенье, как в C (`clock::Time::weekday`).
    pub fn of(weekday: u32) -> Self {
        let (sign, whose, metal) = match weekday % 7 {
            1 => (SignKind::Moon, "Луны", "серебро"),
            2 => (SignKind::Mars, "Марса", "железо"),
            3 => (SignKind::Mercury, "Меркурия", "ртуть"),
            4 => (SignKind::Jupiter, "Юпитера", "олово"),
            5 => (SignKind::Venus, "Венеры", "медь"),
            6 => (SignKind::Saturn, "Сатурна", "свинец"),
            _ => (SignKind::Sun, "Солнца", "золото"),
        };
        Self { sign, whose, metal }
    }

    /// «день Марса · железо».
    pub fn line(&self) -> String {
        format!("день {} · {}", self.whose, self.metal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock;

    #[test]
    fn week_of_planets() {
        let week: Vec<_> = (0..7).map(|d| Day::of(d).sign.glyph()).collect();
        assert_eq!(week, ["☉", "☽", "♂", "☿", "♃", "♀", "♄"]);
        // Тот же порядок, что у часов панели.
        for d in 0..7 {
            assert_eq!(Day::of(d).sign.glyph(), clock::planet(d));
        }
        assert_eq!(Day::of(2).line(), "день Марса · железо");
        assert_eq!(Day::of(1).metal, "серебро");
        assert_eq!(Day::of(3).metal, "ртуть");
        assert_eq!(Day::of(0).line(), "день Солнца · золото");
        assert_eq!(Day::of(9), Day::of(2));
    }

    #[test]
    fn date_of_the_mockup_is_mars() {
        // 22 декабря 2026 — вторник.
        let t = clock::Time {
            year: 2026,
            month: 12,
            day: 22,
            weekday: 2,
            hour: 21,
            minute: 22,
            second: 0,
        };
        assert_eq!(Day::of(t.weekday).sign, SignKind::Mars);
    }
}
