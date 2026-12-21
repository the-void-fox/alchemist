//! Карточка заряда: проценты, сколько осталось до конца или до полного и
//! режим питания (`power.rs`), если его есть кому менять. Всё — из
//! /sys/class/power_supply; несколько батарей считаются вместе.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use mercurius::{layout::Group, ui::Ui, widget::Response};

#[cfg(feature = "bar-power-profiles")]
use super::power::Daemon;
use super::{
    Ask, Facts, Source,
    parts::{Fact, Pick, rule},
    track::{Mood, Track},
};
use crate::bar::Config;

/// Что батарея делает.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Charging,
    Discharging,
    /// Полная или держится у своего предела.
    Idle,
}

/// Все батареи вместе, одно чтение.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Reading {
    state: State,
    percent: u32,
    /// Микроватт-часы: осталось и сколько помещается.
    energy: f64,
    full: f64,
    /// Микроватты: сколько уходит или приходит. `None` — не говорит.
    power: Option<f64>,
}

/// Батареи компьютера из `root` (`/sys/class/power_supply`) — параметр,
/// чтобы проверить на подставных.
fn read(root: &Path) -> Option<Reading> {
    let mut found: Vec<Reading> = Vec::new();
    let mut dirs: Vec<PathBuf> = fs::read_dir(root)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort();
    for dir in dirs {
        let text = |file: &str| {
            let text = fs::read_to_string(dir.join(file)).ok()?;
            Some(text.trim().to_string())
        };
        // Батарея мыши или клавиатуры — не наша.
        if text("type").as_deref() != Some("Battery") || text("scope").as_deref() == Some("Device")
        {
            continue;
        }
        let number = |file: &str| text(file)?.parse::<f64>().ok();
        // Одни батареи считают энергию, другие — заряд: его в энергию
        // переводит напряжение.
        let volts = number("voltage_now").filter(|v| *v > 0.0).unwrap_or(1e6) / 1e6;
        let either = |energy: &str, charge: &str| {
            number(energy).or_else(|| number(charge).map(|c| c * volts))
        };
        let energy = either("energy_now", "charge_now");
        let full = either("energy_full", "charge_full");
        // Разряжаясь, иные драйверы пишут ток отрицательным.
        let power = either("power_now", "current_now").map(f64::abs);
        let percent = match (number("capacity"), energy, full) {
            (Some(p), ..) => p,
            (None, Some(e), Some(f)) if f > 0.0 => 100.0 * e / f,
            _ => continue,
        };
        let state = match text("status").as_deref() {
            Some("Charging") => State::Charging,
            Some("Discharging") => State::Discharging,
            _ => State::Idle,
        };
        found.push(Reading {
            state,
            percent: percent.round().clamp(0.0, 100.0) as u32,
            energy: energy.unwrap_or(0.0),
            full: full.unwrap_or(0.0),
            power,
        });
    }
    let (&first, rest) = found.split_first()?;
    if rest.is_empty() {
        return Some(first);
    }
    let sum = |of: fn(&Reading) -> f64| found.iter().map(of).sum::<f64>();
    let (energy, full) = (sum(|r| r.energy), sum(|r| r.full));
    let is = |state| found.iter().any(|r| r.state == state);
    Some(Reading {
        state: if is(State::Discharging) {
            State::Discharging
        } else if is(State::Charging) {
            State::Charging
        } else {
            State::Idle
        },
        percent: if full > 0.0 {
            (100.0 * energy / full).round().clamp(0.0, 100.0) as u32
        } else {
            first.percent
        },
        energy,
        full,
        power: (found.iter().any(|r| r.power.is_some())).then(|| sum(|r| r.power.unwrap_or(0.0))),
    })
}

/// Мощность скачет каждую секунду — время по ней тоже: сглаживается, как
/// будто смотрят на последние полминуты.
#[derive(Default)]
struct Smooth {
    power: Option<f64>,
    state: Option<State>,
}

impl Smooth {
    const WINDOW: f64 = 30.0;

    /// Прошло `elapsed` секунд, мощность — `power`. Начали или кончили
    /// заряжать — считается заново.
    fn add(&mut self, state: State, power: Option<f64>, elapsed: f64) -> Option<f64> {
        if self.state != Some(state) {
            self.power = None;
            self.state = Some(state);
        }
        let Some(power) = power else {
            return self.power;
        };
        let was = self.power.unwrap_or(power);
        let weight = 1.0 - (-elapsed / Self::WINDOW).exp();
        self.power = Some(was + (power - was) * weight);
        self.power
    }
}

/// Сколько осталось до конца или до полного при мощности `power`.
fn left(r: &Reading, power: Option<f64>) -> Option<Duration> {
    // Меньше десятой ватта — не разряд, а погрешность.
    let power = power.filter(|p| *p > 1e5)?;
    let energy = match r.state {
        State::Discharging => r.energy,
        State::Charging => r.full - r.energy,
        State::Idle => return None,
    };
    let hours = energy.max(0.0) / power;
    // Дольше четырёх суток не бывает: это спящая батарея, а не прогноз.
    (r.full > 0.0 && hours < 96.0).then(|| Duration::from_secs_f64(hours * 3600.0))
}

/// «3 ч 12 мин», «48 мин».
fn span(d: Duration) -> String {
    let minutes = (d.as_secs_f64() / 60.0).round() as u64;
    match (minutes / 60, minutes % 60) {
        (0, 0) => "меньше минуты".into(),
        (0, m) => format!("{m} мин"),
        (h, 0) => format!("{h} ч"),
        (h, m) => format!("{h} ч {m} мин"),
    }
}

/// Режимы питания: какие есть и который сейчас.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profiles {
    pub names: Vec<String>,
    pub active: String,
}

fn profile_name(profile: &str) -> &str {
    match profile {
        "power-saver" => "экономия",
        "balanced" => "баланс",
        "performance" => "мощность",
        other => other,
    }
}

/// Читает батареи и режим в потоке карточки.
pub struct Gauge {
    root: PathBuf,
    smooth: Smooth,
    at: Option<Instant>,
    /// Служба режимов; `None` внутри — её нет, больше не спрашивать.
    #[cfg(feature = "bar-power-profiles")]
    daemon: Option<Option<Daemon>>,
}

impl Gauge {
    pub fn new() -> Self {
        Self {
            root: "/sys/class/power_supply".into(),
            smooth: Smooth::default(),
            at: None,
            #[cfg(feature = "bar-power-profiles")]
            daemon: None,
        }
    }

    #[cfg(feature = "bar-power-profiles")]
    fn profiles(&mut self, asks: &[Ask]) -> Option<Profiles> {
        let daemon = self.daemon.get_or_insert_with(Daemon::find).as_ref()?;
        if let Some(Ask::Profile(name)) = asks.last() {
            daemon.set(name);
        }
        daemon.read()
    }

    #[cfg(not(feature = "bar-power-profiles"))]
    fn profiles(&mut self, _: &[Ask]) -> Option<Profiles> {
        None
    }
}

impl Source for Gauge {
    fn read(&mut self, asks: Vec<Ask>) -> Box<dyn Facts> {
        let reading = read(&self.root);
        let now = Instant::now();
        let elapsed = (self.at.replace(now)).map_or(0.0, |at| (now - at).as_secs_f64());
        let left = reading.and_then(|r| {
            let power = self.smooth.add(r.state, r.power, elapsed);
            left(&r, power)
        });
        Box::new(Charge {
            now: reading.map(|r| (r.state, r.percent)),
            left,
            profiles: self.profiles(&asks),
        })
    }
}

/// Что на карточке.
struct Charge {
    now: Option<(State, u32)>,
    left: Option<Duration>,
    profiles: Option<Profiles>,
}

impl Facts for Charge {
    fn shape(&self) -> String {
        self.profiles
            .as_ref()
            .map_or(String::new(), |p| p.names.join("\n"))
    }

    fn build(&self, ui: &mut Ui, _: &Config) {
        ui.push(Fact::new("title", "заряд"));
        ui.push(Track::new("charge", "Заряд", 100, 1).still().unit("%"));
        ui.push(Fact::new("left", ""));
        if let Some(p) = &self.profiles {
            rule(ui);
            ui.push(Fact::new("mode", "режим"));
            ui.group(Group::row().gap(4.0), |ui| {
                for (n, name) in p.names.iter().enumerate() {
                    ui.push(Pick::new(&format!("profile:{n}"), profile_name(name)));
                }
            });
        }
    }

    fn fill(&self, ui: &mut Ui, c: &Config) -> bool {
        let mut changed = false;
        let (state, percent) = self.now.unwrap_or((State::Idle, 0));
        if let Some(track) = ui.get_mut::<Track>("charge") {
            let low = state == State::Discharging && percent < c.battery.warn;
            changed |= track.set(percent, if low { Mood::Alarm } else { Mood::Plain });
        }
        if let Some(fact) = ui.get_mut::<Fact>("left") {
            let time = self.left.map_or("считаю…".into(), span);
            changed |= match state {
                State::Discharging => fact.set("до конца", &time),
                State::Charging => fact.set("до полного", &time),
                State::Idle if percent >= 95 => fact.set("от сети", "заряжено"),
                State::Idle => fact.set("от сети", "не заряжается"),
            };
        }
        if let Some(p) = &self.profiles {
            for (n, name) in p.names.iter().enumerate() {
                if let Some(pick) = ui.get_mut::<Pick>(&format!("profile:{n}")) {
                    changed |= pick.set(*name == p.active);
                }
            }
        }
        changed
    }

    fn respond(&mut self, id: &str, response: &Response, _: &Config) -> Vec<Ask> {
        let (Some(p), Response::Clicked) = (&mut self.profiles, response) else {
            return Vec::new();
        };
        let picked = (id.strip_prefix("profile:"))
            .and_then(|n| p.names.get(n.parse::<usize>().ok()?))
            .filter(|name| **name != p.active);
        let Some(name) = picked.cloned() else {
            return Vec::new();
        };
        p.active = name.clone();
        vec![Ask::Profile(name)]
    }

    /// Стрелки ходят от нынешнего режима.
    fn first(&self) -> Option<String> {
        let p = self.profiles.as_ref()?;
        let n = p.names.iter().position(|name| *name == p.active)?;
        Some(format!("profile:{n}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake(PathBuf);

    impl Fake {
        fn new(name: &str) -> Self {
            let root = format!("mercurius-battery-{name}-{}", std::process::id());
            let root = std::env::temp_dir().join(root);
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }
        fn supply(&self, name: &str, files: &[(&str, &str)]) {
            let dir = self.0.join(name);
            fs::create_dir_all(&dir).unwrap();
            for (file, text) in files {
                fs::write(dir.join(file), format!("{text}\n")).unwrap();
            }
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const BATTERY: (&str, &str) = ("type", "Battery");

    #[test]
    fn energy_battery_and_strangers() {
        let root = Fake::new("energy");
        assert_eq!(read(&root.0), None);
        assert_eq!(read(&root.0.join("нет")), None);
        root.supply("AC", &[("type", "Mains"), ("online", "1")]);
        root.supply("mouse", &[BATTERY, ("scope", "Device"), ("capacity", "5")]);
        assert_eq!(read(&root.0), None, "батарея мыши — не наша");
        let files = [
            BATTERY,
            ("status", "Discharging"),
            ("capacity", "64"),
            ("energy_now", "32000000"),
            ("energy_full", "50000000"),
            ("power_now", "10000000"),
        ];
        root.supply("BAT0", &files);
        let r = read(&root.0).unwrap();
        assert_eq!((r.state, r.percent), (State::Discharging, 64));
        assert_eq!(left(&r, r.power).map(span).as_deref(), Some("3 ч 12 мин"));
        // Заряжается: считать до полного.
        root.supply("BAT0", &[("status", "Charging")]);
        let r = read(&root.0).unwrap();
        assert_eq!(left(&r, r.power).map(span).as_deref(), Some("1 ч 48 мин"));
        root.supply("BAT0", &[("status", "Not charging")]);
        let r = read(&root.0).unwrap();
        assert_eq!((r.state, left(&r, r.power)), (State::Idle, None));
    }

    #[test]
    fn charge_battery_with_negative_current() {
        let root = Fake::new("charge");
        let files = [
            BATTERY,
            ("status", "Discharging"),
            ("capacity", "50"),
            ("charge_now", "2000000"),
            ("charge_full", "4000000"),
            ("current_now", "-1000000"),
            ("voltage_now", "12000000"),
        ];
        root.supply("BAT0", &files);
        let r = read(&root.0).unwrap();
        assert_eq!((r.energy, r.power), (24e6, Some(12e6)));
        assert_eq!(left(&r, r.power).map(span).as_deref(), Some("2 ч"));
    }

    #[test]
    fn two_batteries_count_together() {
        let root = Fake::new("two");
        let full = ("energy_full", "20000000");
        let a = [("status", "Discharging"), ("energy_now", "10000000")];
        let a = [&a[..], &[BATTERY, full, ("power_now", "5000000")]].concat();
        let b = [("status", "Unknown"), ("energy_now", "20000000")];
        let b = [&b[..], &[BATTERY, full, ("power_now", "0")]].concat();
        root.supply("BAT0", &a);
        root.supply("BAT1", &b);
        let r = read(&root.0).unwrap();
        assert_eq!((r.state, r.percent), (State::Discharging, 75));
        assert_eq!(left(&r, r.power).map(span).as_deref(), Some("6 ч"));
    }

    #[test]
    fn no_guess_without_power() {
        let r = Reading {
            state: State::Discharging,
            percent: 50,
            energy: 25e6,
            full: 50e6,
            power: None,
        };
        assert_eq!(left(&r, None), None);
        assert_eq!(left(&r, Some(0.0)), None);
        assert_eq!(left(&r, Some(2e5)), None, "пять суток — не прогноз");
        assert_eq!(left(&Reading { full: 0.0, ..r }, Some(1e7)), None);
        assert_eq!(span(Duration::from_secs(20)), "меньше минуты");
        assert_eq!(span(Duration::from_secs(48 * 60)), "48 мин");
    }

    #[test]
    fn power_is_smoothed_until_the_plug_changes() {
        let mut s = Smooth::default();
        assert_eq!(s.add(State::Discharging, Some(10e6), 0.0), Some(10e6));
        // Скачок на секунду время почти не двигает.
        let jump = s.add(State::Discharging, Some(40e6), 1.0).unwrap();
        assert!(jump > 10e6 && jump < 12e6, "{jump}");
        for _ in 0..180 {
            s.add(State::Discharging, Some(20e6), 1.0);
        }
        let settled = s.add(State::Discharging, None, 1.0).unwrap();
        assert!((settled - 20e6).abs() < 1e5, "{settled}");
        assert_eq!(s.add(State::Charging, Some(45e6), 1.0), Some(45e6));
    }

    #[test]
    fn picking_a_profile() {
        let c = crate::bar::tests::bar("").config;
        let names: Vec<String> = ["power-saver", "balanced"].map(String::from).into();
        let mut charge = Charge {
            now: Some((State::Idle, 100)),
            left: None,
            profiles: Some(Profiles {
                names,
                active: "balanced".into(),
            }),
        };
        let mut click = |id: &str| charge.respond(id, &Response::Clicked, &c);
        assert_eq!(click("profile:0"), [Ask::Profile("power-saver".into())]);
        assert!(click("profile:0").is_empty(), "уже он");
        assert!(click("profile:7").is_empty());
        assert!(click("left").is_empty());
        assert_eq!(profile_name("balanced"), "баланс");
        assert_eq!(profile_name("cool"), "cool");
    }
}
