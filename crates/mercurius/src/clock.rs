#![cfg_attr(not(feature = "bar"), allow(dead_code))]

//! Местное время без зависимостей: `localtime_r` из libc (часовой пояс —
//! TZ или /etc/localtime, как у всех программ). Дни недели — с планетами,
//! как в старых календарях: понедельник Луны, вторник Марса…

use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Time {
    pub year: i32,
    /// С 1.
    pub month: u32,
    pub day: u32,
    /// 0 — воскресенье, как в C.
    pub weekday: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

unsafe extern "C" {
    /// Перечитать часовой пояс (TZ, /etc/localtime): в крейте libc её нет.
    fn tzset();
}

/// Сейчас, по местному времени.
pub fn now() -> Time {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()) as libc::time_t;
    // SAFETY: tzset и localtime_r — потокобезопасные функции libc; tm —
    // простая структура, которую localtime_r заполняет целиком.
    let tm = unsafe {
        tzset();
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        tm
    };
    Time {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        weekday: tm.tm_wday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
    }
}

/// Сколько ждать до следующей минуты (секунды): часы тикают ровно.
pub fn until_next(seconds: bool) -> Duration {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let period = if seconds { 1_000 } else { 60_000 };
    let ms = since.as_millis() as u64 % period;
    // Чуть позже границы: не проснуться на 59-й секунде.
    Duration::from_millis(period - ms + 20)
}

/// Планета дня недели.
pub fn planet(weekday: u32) -> &'static str {
    ["☉", "☽", "♂", "☿", "♃", "♀", "♄"][weekday as usize % 7]
}

pub fn weekday_short(weekday: u32) -> &'static str {
    ["вс", "пн", "вт", "ср", "чт", "пт", "сб"][weekday as usize % 7]
}

pub fn weekday_long(weekday: u32) -> &'static str {
    [
        "воскресенье",
        "понедельник",
        "вторник",
        "среда",
        "четверг",
        "пятница",
        "суббота",
    ][weekday as usize % 7]
}

pub fn month_short(month: u32) -> &'static str {
    [
        "янв", "фев", "мар", "апр", "май", "июн", "июл", "авг", "сен", "окт", "ноя", "дек",
    ][(month as usize + 11) % 12]
}

/// Месяц в родительном падеже: «15 декабря».
pub fn month_genitive(month: u32) -> &'static str {
    [
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
    ][(month as usize + 11) % 12]
}

impl Time {
    pub fn clock(&self, seconds: bool) -> String {
        if seconds {
            format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
        } else {
            format!("{:02}:{:02}", self.hour, self.minute)
        }
    }

    /// «пн 15 дек».
    pub fn date_short(&self) -> String {
        format!(
            "{} {} {}",
            weekday_short(self.weekday),
            self.day,
            month_short(self.month)
        )
    }

    /// «понедельник, 15 декабря 2026».
    pub fn date_long(&self) -> String {
        format!(
            "{}, {} {} {}",
            weekday_long(self.weekday),
            self.day,
            month_genitive(self.month),
            self.year
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        let t = Time {
            year: 2026,
            month: 12,
            day: 15,
            weekday: 2,
            hour: 3,
            minute: 7,
            second: 9,
        };
        assert_eq!(t.clock(false), "03:07");
        assert_eq!(t.clock(true), "03:07:09");
        assert_eq!(t.date_short(), "вт 15 дек");
        assert_eq!(t.date_long(), "вторник, 15 декабря 2026");
        assert_eq!(planet(t.weekday), "♂");
        assert_eq!(month_short(1), "янв");
    }

    #[test]
    fn next_tick_is_within_period() {
        let d = until_next(false);
        assert!(d > Duration::ZERO && d <= Duration::from_millis(60_020));
        let d = until_next(true);
        assert!(d <= Duration::from_millis(1_020));
    }

    #[test]
    fn now_is_sane() {
        let t = now();
        assert!(t.year >= 2024 && (1..=12).contains(&t.month) && t.weekday < 7);
    }
}
