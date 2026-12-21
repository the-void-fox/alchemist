//! «Не беспокоить» по расписанию: с `from` до `to` (можно через полночь), в
//! выбранные дни. Ручное переключение главнее до ближайшей границы
//! расписания, потом снова решает расписание. Опроса нет: таймер ставится
//! до следующей границы (и не дальше `MAX_WAIT`, чтобы после сна машины и
//! перевода часов не отстать надолго); уведомление, пришедшее между
//! тиками, всё равно смотрит на настоящее время.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::QuietConfig;
use crate::clock;

/// Дольше не спим: сон машины и перевод часов таймер не замечает.
const MAX_WAIT: Duration = Duration::from_secs(15 * 60);
const DAY: u32 = 24 * 60;

/// Какой сейчас момент: в Unix-секундах и по местным часам.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moment {
    pub unix: u64,
    /// 0 — воскресенье.
    pub weekday: u32,
    /// Минуты от полуночи.
    pub minute: u32,
    pub second: u32,
}

impl Moment {
    pub fn now() -> Self {
        let t = clock::now();
        Self {
            unix: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            weekday: t.weekday,
            minute: t.hour * 60 + t.minute,
            second: t.second,
        }
    }
}

/// «23:00» → минуты от полуночи.
pub fn parse_time(text: &str) -> Result<u32, String> {
    let bad = || format!("время «{text}» — нужно ЧЧ:ММ, например 23:00");
    let (h, m) = text.trim().split_once(':').ok_or_else(bad)?;
    let (h, m): (u32, u32) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    if h > 23 || m > 59 {
        return Err(bad());
    }
    Ok(h * 60 + m)
}

fn parse_day(text: &str) -> Result<usize, String> {
    let lower = text.trim().to_lowercase();
    let names: [&[&str]; 7] = [
        &["sun", "вс"],
        &["mon", "пн"],
        &["tue", "вт"],
        &["wed", "ср"],
        &["thu", "чт"],
        &["fri", "пт"],
        &["sat", "сб"],
    ];
    names
        .iter()
        .position(|n| n.contains(&lower.as_str()))
        .ok_or_else(|| format!("день «{text}» — нужно mon…sun или пн…вс"))
}

fn clock_text(minute: u32) -> String {
    format!("{:02}:{:02}", minute / 60 % 24, minute % 60)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schedule {
    from: u32,
    to: u32,
    days: [bool; 7],
}

impl Schedule {
    pub fn new(config: &QuietConfig) -> Result<Self, String> {
        let from = parse_time(&config.from)?;
        let to = parse_time(&config.to)?;
        if from == to {
            return Err("from и to совпадают: тишины не будет вовсе".into());
        }
        let mut days = [config.days.is_empty(); 7];
        for d in &config.days {
            days[parse_day(d)?] = true;
        }
        Ok(Self { from, to, days })
    }

    /// Тишина по расписанию в этот день и минуту? Начало — включительно,
    /// конец — нет: в 23:00 уже тихо, в 08:00 уже нет.
    pub fn active(&self, weekday: u32, minute: u32) -> bool {
        let today = self.days[weekday as usize % 7];
        let yesterday = self.days[(weekday as usize + 6) % 7];
        if self.from < self.to {
            today && (self.from..self.to).contains(&minute)
        } else {
            (today && minute >= self.from) || (yesterday && minute < self.to)
        }
    }

    /// Через сколько минут расписание сменит решение (не меньше 1). `None`
    /// — не сменит никогда (ни одного дня).
    pub fn next_change(&self, weekday: u32, minute: u32) -> Option<u32> {
        let now = self.active(weekday, minute);
        (1..=8 * DAY).find(|k| {
            let t = minute + k;
            self.active((weekday + t / DAY) % 7, t % DAY) != now
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Manual {
    on: bool,
    /// До какого момента (Unix); `None` — пока не переключат.
    until: Option<u64>,
}

pub struct Quiet {
    schedule: Option<Schedule>,
    /// Что решает ключ `do-not-disturb`, когда расписания нет.
    base: bool,
    manual: Option<Manual>,
}

impl Quiet {
    pub fn new(config: &QuietConfig, base: bool) -> Result<Self, String> {
        Ok(Self {
            schedule: config.enable.then(|| Schedule::new(config)).transpose()?,
            base,
            manual: None,
        })
    }

    /// Новые настройки: ручное переключение остаётся, пока не кончится, —
    /// кроме случая, когда в файле поменяли `do-not-disturb`: это главнее.
    /// Расписание не разобрать — работает без него.
    pub fn reconfigure(&mut self, config: &QuietConfig, base: bool) -> Result<(), String> {
        if base != self.base {
            self.manual = None;
        }
        self.base = base;
        self.schedule = None;
        self.schedule = config.enable.then(|| Schedule::new(config)).transpose()?;
        Ok(())
    }

    /// Расписание не разобрать — работает без него.
    pub fn without_schedule(base: bool) -> Self {
        Self {
            schedule: None,
            base,
            manual: None,
        }
    }

    #[cfg(test)]
    pub fn scheduled(&self) -> bool {
        self.schedule.is_some()
    }

    fn manual_at(&self, now: &Moment) -> Option<Manual> {
        self.manual
            .filter(|m| m.until.is_none_or(|until| now.unix < until))
    }

    /// Не беспокоить сейчас?
    pub fn effective(&self, now: &Moment) -> bool {
        if let Some(m) = self.manual_at(now) {
            return m.on;
        }
        match &self.schedule {
            Some(s) => s.active(now.weekday, now.minute),
            None => self.base,
        }
    }

    /// Переключили вручную на `on`. Если расписание и так того же мнения —
    /// ручное не нужно; иначе оно держится до границы расписания.
    pub fn set_manual(&mut self, on: bool, now: &Moment) {
        let Some(s) = &self.schedule else {
            self.manual = Some(Manual { on, until: None });
            return;
        };
        if s.active(now.weekday, now.minute) == on {
            self.manual = None;
            return;
        }
        let until = s
            .next_change(now.weekday, now.minute)
            .map(|k| now.unix - u64::from(now.second) + u64::from(k) * 60);
        self.manual = Some(Manual { on, until });
    }

    /// Через сколько пересчитать: до границы расписания, но не дольше
    /// `MAX_WAIT`. `None` — считать нечего (расписания нет).
    pub fn wait(&self, now: &Moment) -> Option<Duration> {
        let s = self.schedule.as_ref()?;
        let to_change = s
            .next_change(now.weekday, now.minute)
            .map(|k| Duration::from_secs(u64::from(k) * 60 - u64::from(now.second)));
        // Чуть позже границы: не проснуться на последней секунде.
        Some(
            to_change
                .map_or(MAX_WAIT, |d| d.min(MAX_WAIT))
                .max(Duration::from_secs(1))
                + Duration::from_millis(50),
        )
    }

    /// Подпись под переключателем: до какого времени тихо или по какому
    /// расписанию.
    pub fn caption(&self, now: &Moment) -> String {
        let on = self.effective(now);
        let boundary = self
            .schedule
            .as_ref()
            .and_then(|s| s.next_change(now.weekday, now.minute))
            .map(|k| clock_text(now.minute + k));
        let manual = self.manual_at(now);
        match (on, boundary) {
            (true, Some(at)) if manual.is_none_or(|m| m.until.is_some()) => format!("до {at}"),
            (true, _) => "пока не выключите".into(),
            (false, Some(at)) => match manual {
                Some(_) => format!("до {at}, потом по расписанию"),
                None => format!("по расписанию с {at}"),
            },
            (false, None) => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(from: &str, to: &str, days: &[&str]) -> QuietConfig {
        QuietConfig {
            enable: true,
            from: from.into(),
            to: to.into(),
            days: days.iter().map(|d| d.to_string()).collect(),
        }
    }

    fn at(weekday: u32, h: u32, m: u32) -> Moment {
        // Неделя с воскресенья 0 часов: один счёт и для Unix, и для часов.
        Moment {
            unix: 1_000_000 + u64::from(weekday * DAY + h * 60 + m) * 60,
            weekday,
            minute: h * 60 + m,
            second: 0,
        }
    }

    #[test]
    fn keys_are_parsed() {
        assert_eq!(parse_time("08:05"), Ok(485));
        assert_eq!(parse_time(" 23:59 "), Ok(1439));
        assert!(parse_time("24:00").is_err());
        assert!(parse_time("8").is_err());
        assert!(parse_time("08:60").is_err());
        assert!(Schedule::new(&config("08:00", "08:00", &[])).is_err());
        assert!(Schedule::new(&config("22:00", "07:00", &["пятница"])).is_err());
        let s = Schedule::new(&config("22:00", "07:00", &["Пн", "fri"])).unwrap();
        assert_eq!(s.days, [false, true, false, false, false, true, false]);
        assert_eq!(
            Schedule::new(&config("1:00", "2:00", &[])).unwrap().days,
            [true; 7]
        );
    }

    #[test]
    fn spans_midnight() {
        let s = Schedule::new(&config("23:00", "08:00", &[])).unwrap();
        assert!(!s.active(3, 22 * 60 + 59));
        // Начало — включительно, конец — нет.
        assert!(s.active(3, 23 * 60));
        assert!(s.active(4, 0));
        assert!(s.active(4, 7 * 60 + 59));
        assert!(!s.active(4, 8 * 60));
        assert!(!s.active(4, 12 * 60));
    }

    #[test]
    fn same_day_window() {
        let s = Schedule::new(&config("13:00", "14:30", &[])).unwrap();
        assert!(!s.active(2, 12 * 60 + 59));
        assert!(s.active(2, 13 * 60));
        assert!(s.active(2, 14 * 60 + 29));
        assert!(!s.active(2, 14 * 60 + 30));
    }

    #[test]
    fn days_start_the_quiet() {
        // Тихо с пятницы на субботу: утром субботы ещё тихо, вечером
        // субботы — уже нет.
        let s = Schedule::new(&config("23:00", "08:00", &["fri"])).unwrap();
        assert!(s.active(5, 23 * 60 + 30));
        assert!(s.active(6, 3 * 60));
        assert!(!s.active(6, 23 * 60 + 30));
        assert!(!s.active(5, 3 * 60), "утром пятницы — след четверга");
        assert!(!s.active(0, 3 * 60));
    }

    #[test]
    fn next_change_counts_minutes() {
        let s = Schedule::new(&config("23:00", "08:00", &[])).unwrap();
        assert_eq!(s.next_change(3, 22 * 60 + 59), Some(1));
        assert_eq!(s.next_change(3, 12 * 60), Some(11 * 60));
        // Через полночь и в следующую неделю.
        assert_eq!(s.next_change(6, 23 * 60 + 30), Some(8 * 60 + 30));
        let fri = Schedule::new(&config("23:00", "08:00", &["fri"])).unwrap();
        assert_eq!(fri.next_change(5, 23 * 60), Some(9 * 60));
        assert_eq!(fri.next_change(6, 8 * 60), Some(6 * DAY + 15 * 60));
    }

    #[test]
    fn manual_wins_until_the_next_boundary() {
        let mut q = Quiet::new(&config("23:00", "08:00", &[]), false).unwrap();
        // Вечером включили сами, до 23:00 — не по расписанию.
        let evening = at(3, 21, 0);
        assert!(!q.effective(&evening));
        q.set_manual(true, &evening);
        assert!(q.effective(&evening));
        assert!(q.effective(&at(3, 22, 59)));
        // В 23:00 расписание решает то же самое, ручное кончилось.
        assert!(q.effective(&at(3, 23, 0)));
        assert!(q.effective(&at(4, 7, 59)));
        assert!(!q.effective(&at(4, 8, 0)));
        // Ночью выключили сами: тихо не будет до 08:00, потом — по
        // расписанию (днём его и нет), вечером снова тихо.
        let night = at(4, 1, 0);
        assert!(q.effective(&night));
        q.set_manual(false, &night);
        assert!(!q.effective(&night));
        assert!(!q.effective(&at(4, 7, 59)));
        assert!(!q.effective(&at(4, 8, 0)));
        assert!(q.effective(&at(4, 23, 0)));
        // Совпало с расписанием — ручного нет.
        q.set_manual(true, &at(4, 23, 30));
        assert!(q.manual.is_none());
    }

    #[test]
    fn boundary_at_the_exact_minute() {
        let mut q = Quiet::new(&config("23:00", "08:00", &[]), false).unwrap();
        let mut late = at(3, 22, 59);
        late.second = 30;
        late.unix += 30;
        q.set_manual(false, &at(3, 12, 0));
        assert!(q.manual.is_none());
        // Ручное «включить» в 22:59:30 живёт до 23:00:00 ровно.
        q.set_manual(true, &late);
        let until = q.manual.unwrap().until.unwrap();
        assert_eq!(until, late.unix + 30);
        let mut edge = at(3, 23, 0);
        edge.unix = until;
        assert!(q.manual_at(&edge).is_none() && q.effective(&edge));
        // Таймер: до границы 30 с (и чуть-чуть сверху).
        let wait = q.wait(&late).unwrap();
        assert!(wait >= Duration::from_secs(30) && wait < Duration::from_secs(31));
    }

    #[test]
    fn without_schedule_manual_stays() {
        let mut off = config("23:00", "08:00", &[]);
        off.enable = false;
        let mut q = Quiet::new(&off, false).unwrap();
        assert!(!q.scheduled() && q.wait(&at(1, 1, 1)).is_none());
        q.set_manual(true, &at(1, 12, 0));
        assert!(q.effective(&at(5, 3, 0)));
        assert_eq!(q.caption(&at(5, 3, 0)), "пока не выключите");
        // Ключ в файле поменяли — он главнее ручного.
        q.reconfigure(&off, true).unwrap();
        assert!(q.effective(&at(5, 3, 0)));
        // Расписание не разобрать: работает без него, ошибка — наверх.
        let mut bad = config("25:00", "08:00", &[]);
        bad.enable = true;
        assert!(q.reconfigure(&bad, true).is_err() && !q.scheduled());
    }

    #[test]
    fn wait_is_capped_and_captions_name_the_time() {
        let q = Quiet::new(&config("23:00", "08:00", &[]), false).unwrap();
        assert_eq!(
            q.wait(&at(2, 12, 0)).unwrap(),
            MAX_WAIT + Duration::from_millis(50)
        );
        assert_eq!(q.caption(&at(2, 12, 0)), "по расписанию с 23:00");
        assert_eq!(q.caption(&at(2, 23, 30)), "до 08:00");
        assert_eq!(q.caption(&at(3, 1, 0)), "до 08:00");
    }
}
