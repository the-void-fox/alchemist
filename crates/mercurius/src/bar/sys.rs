//! Опрос системы для панели — в своём потоке, раз в `interval`: процессор
//! и память (/proc), сеть (маршрут по умолчанию и счётчики /sys), заряд
//! (/sys/class/power_supply), VPN (/sys/class/net), громкость (`wpctl`,
//! PipeWire). Только чтение файлов и одна маленькая команда: ничего в сеть.
//!
//! Что выключено в настройках, не опрашивается.

use std::{
    fs,
    path::Path,
    sync::mpsc::{Receiver, RecvTimeoutError, Sender as StdSender, channel},
    time::{Duration, Instant},
};

use mercurius::shell::Sender;

use crate::audio;
pub use crate::audio::Audio;

/// Что опрашивать.
#[derive(Clone, Copy, Debug, Default)]
pub struct Want {
    pub cpu: bool,
    pub memory: bool,
    pub network: bool,
    pub battery: bool,
    pub vpn: bool,
    pub audio: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// Занятость процессора, 0–100.
    pub cpu: Option<f64>,
    /// Занятая память, 0–100.
    pub memory: Option<f64>,
    pub network: Option<Network>,
    pub battery: Option<Battery>,
    /// Имена поднятых туннелей; пусто — VPN нет.
    pub vpn: Vec<String>,
    pub audio: Option<Audio>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Network {
    /// Через что маршрут по умолчанию; `None` — сети нет.
    pub interface: Option<String>,
    pub wireless: bool,
    /// Байт в секунду.
    pub down: f64,
    pub up: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Battery {
    pub percent: u32,
    pub charging: bool,
    pub full: bool,
}

/// Сообщение программе.
pub struct Polled(pub Snapshot);

/// Запустить опрос. Отправить в возвращённое — опросить сейчас же (после
/// щелчка по громкости).
pub fn start(sender: Sender, want: Want, interval: Duration) -> StdSender<()> {
    let (poke, pokes) = channel();
    let spawned = std::thread::Builder::new()
        .name("bar-poll".into())
        .spawn(move || poll_loop(&sender, want, interval, &pokes));
    if let Err(e) = spawned {
        tracing::warn!("опрос системы: {e}");
    }
    poke
}

fn poll_loop(sender: &Sender, want: Want, interval: Duration, pokes: &Receiver<()>) {
    let mut cpu = CpuMeter::default();
    let mut net = NetMeter::default();
    let mut last = None;
    loop {
        let snapshot = Snapshot {
            cpu: want.cpu.then(|| cpu.sample()).flatten(),
            memory: want.memory.then(memory).flatten(),
            network: want.network.then(|| net.sample()),
            battery: want.battery.then(battery).flatten(),
            vpn: if want.vpn {
                active_vpns(Path::new("/sys/class/net"))
            } else {
                Vec::new()
            },
            audio: want.audio.then(audio::get).flatten(),
        };
        if last.as_ref() != Some(&snapshot) {
            if sender.send(Box::new(Polled(snapshot.clone()))).is_err() {
                return;
            }
            last = Some(snapshot);
        }
        match pokes.recv_timeout(interval) {
            Ok(()) => {
                // Щелчок по громкости: wpctl уже успел.
                std::thread::sleep(Duration::from_millis(30));
                while pokes.try_recv().is_ok() {}
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[derive(Default)]
struct CpuMeter {
    last: Option<(u64, u64)>,
}

impl CpuMeter {
    fn sample(&mut self) -> Option<f64> {
        let (busy, total) = parse_stat(&fs::read_to_string("/proc/stat").ok()?)?;
        let out = self.last.and_then(|(b, t)| {
            let dt = total.saturating_sub(t);
            (dt > 0).then(|| 100.0 * busy.saturating_sub(b) as f64 / dt as f64)
        });
        self.last = Some((busy, total));
        // Первый замер — без прошлого: покажем со второго.
        out
    }
}

/// Занятое и всё время процессора из первой строки /proc/stat.
fn parse_stat(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().next()?.strip_prefix("cpu ")?;
    let v: Vec<u64> = line
        .split_whitespace()
        .filter_map(|x| x.parse().ok())
        .collect();
    if v.len() < 4 {
        return None;
    }
    // user nice system idle iowait irq softirq steal …; guest уже внутри user.
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    let total: u64 = v.iter().take(8).sum();
    Some((total - idle, total))
}

fn memory() -> Option<f64> {
    parse_meminfo(&fs::read_to_string("/proc/meminfo").ok()?)
}

fn parse_meminfo(text: &str) -> Option<f64> {
    let field = |name: &str| -> Option<f64> {
        text.lines()
            .find_map(|l| l.strip_prefix(name))
            .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
    };
    let total = field("MemTotal:")?;
    let available = field("MemAvailable:")?;
    (total > 0.0).then(|| 100.0 * (total - available) / total)
}

#[derive(Default)]
struct NetMeter {
    last: Option<(String, u64, u64, Instant)>,
}

impl NetMeter {
    fn sample(&mut self) -> Network {
        let interface = fs::read_to_string("/proc/net/route")
            .ok()
            .and_then(|t| default_route(&t));
        let Some(name) = interface else {
            self.last = None;
            return Network {
                interface: None,
                wireless: false,
                down: 0.0,
                up: 0.0,
            };
        };
        let dir = Path::new("/sys/class/net").join(&name);
        let read = |f: &str| -> u64 {
            fs::read_to_string(dir.join("statistics").join(f))
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0)
        };
        let (rx, tx, now) = (read("rx_bytes"), read("tx_bytes"), Instant::now());
        let (down, up) = match &self.last {
            Some((n, lrx, ltx, at)) if *n == name => {
                let dt = now.duration_since(*at).as_secs_f64().max(0.001);
                (
                    rx.saturating_sub(*lrx) as f64 / dt,
                    tx.saturating_sub(*ltx) as f64 / dt,
                )
            }
            _ => (0.0, 0.0),
        };
        self.last = Some((name.clone(), rx, tx, now));
        Network {
            wireless: dir.join("wireless").exists() || dir.join("phy80211").exists(),
            interface: Some(name),
            down,
            up,
        }
    }
}

/// Интерфейс маршрута по умолчанию (с наименьшей метрикой).
pub fn default_route(table: &str) -> Option<String> {
    table
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            // Iface Destination Gateway Flags RefCnt Use Metric Mask …
            let up = u32::from_str_radix(f.get(3)?, 16).ok()? & 1 == 1;
            let default = *f.get(1)? == "00000000" && *f.get(7)? == "00000000";
            if !(up && default) {
                return None;
            }
            Some((f.get(6)?.parse::<u32>().ok()?, f[0].to_string()))
        })
        .min()
        .map(|(_, name)| name)
}

fn battery() -> Option<Battery> {
    let dir = fs::read_dir("/sys/class/power_supply").ok()?;
    for entry in dir.flatten() {
        let path = entry.path();
        let read = |f: &str| fs::read_to_string(path.join(f)).map(|s| s.trim().to_string());
        if read("type").ok().as_deref() != Some("Battery") {
            continue;
        }
        // Батарея мыши или клавиатуры — не наша.
        if read("scope").ok().as_deref() == Some("Device") {
            continue;
        }
        let percent = read("capacity").ok()?.parse().ok()?;
        let status = read("status").unwrap_or_default();
        return Some(Battery {
            percent,
            charging: status == "Charging",
            full: status == "Full" || status == "Not charging" && percent >= 95,
        });
    }
    None
}

/// Поднятые VPN-туннели: каталог интерфейсов (`/sys/class/net`) — параметр.
/// Имя для показа: у WireGuard — имя интерфейса, у Tailscale — `tailscale`,
/// у Mullvad — `mullvad`. Порядок — по имени интерфейса.
fn active_vpns(root: &Path) -> Vec<String> {
    let Ok(dir) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut found: Vec<(String, String)> = dir
        .flatten()
        .filter_map(|e| {
            let iface = e.file_name().to_string_lossy().into_owned();
            let shown = vpn_name(&e.path(), &iface)?;
            Some((iface, shown))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, shown)| shown).collect()
}

/// Имя туннеля, если интерфейс — поднятый VPN.
fn vpn_name(dir: &Path, iface: &str) -> Option<String> {
    let shown = if iface.contains("mullvad") {
        "mullvad".to_string()
    } else if iface == "tailscale0" {
        "tailscale".to_string()
    } else if fs::read_to_string(dir.join("uevent"))
        .is_ok_and(|t| t.lines().any(|l| l.trim() == "DEVTYPE=wireguard"))
    {
        iface.to_string()
    } else {
        return None;
    };
    // IFF_UP; `operstate` у WireGuard всегда `unknown`, на него не смотрим.
    let flags = fs::read_to_string(dir.join("flags")).ok()?;
    let flags = u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16).ok()?;
    (flags & 1 == 1).then_some(shown)
}

/// Байты в секунду — коротко: «0», «12K», «1.2M», «34M».
pub fn rate(bytes: f64) -> String {
    let k = bytes / 1024.0;
    if k < 1.0 {
        "0".into()
    } else if k < 1000.0 {
        format!("{k:.0}K")
    } else if k < 10.0 * 1024.0 {
        format!("{:.1}M", k / 1024.0)
    } else {
        format!("{:.0}M", k / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_parsing() {
        let stat = "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4\n";
        assert_eq!(parse_stat(stat), Some((150, 1000)));
        let mem = "MemTotal:       16000000 kB\nMemFree: 1 kB\nMemAvailable:    4000000 kB\n";
        assert_eq!(parse_meminfo(mem), Some(75.0));
    }

    #[test]
    fn route_picks_lowest_metric_default() {
        let table = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
            wlo1\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\t0\t0\n\
            eno2\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n\
            eno2\t0001A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";
        assert_eq!(default_route(table).as_deref(), Some("eno2"));
        assert_eq!(default_route("Iface\tDestination\n"), None);
    }

    /// Подставной интерфейс во временном каталоге.
    fn fake_iface(root: &Path, name: &str, uevent: &str, flags: &str) {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("uevent"), uevent).unwrap();
        fs::write(dir.join("flags"), flags).unwrap();
    }

    #[test]
    fn vpn_detection() {
        let root = std::env::temp_dir().join(format!("mercurius-vpn-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        assert!(active_vpns(&root).is_empty());
        fake_iface(&root, "eno2", "INTERFACE=eno2\n", "0x1003\n");
        fake_iface(
            &root,
            "wg0",
            "INTERFACE=wg0\nDEVTYPE=wireguard\n",
            "0x80d1\n",
        );
        fake_iface(&root, "wg1", "DEVTYPE=wireguard\n", "0x80d0\n");
        fake_iface(&root, "tailscale0", "INTERFACE=tailscale0\n", "0x11\n");
        assert_eq!(active_vpns(&root), ["tailscale", "wg0"]);
        fake_iface(&root, "wg0-mullvad", "DEVTYPE=wireguard\n", "0x80d1\n");
        assert_eq!(active_vpns(&root), ["tailscale", "wg0", "mullvad"]);
        assert!(active_vpns(&root.join("нет-такого")).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn volume_and_rates() {
        assert_eq!(rate(100.0), "0");
        assert_eq!(rate(12.0 * 1024.0), "12K");
        assert_eq!(rate(1.25 * 1024.0 * 1024.0), "1.2M");
        assert_eq!(rate(34.0 * 1024.0 * 1024.0), "34M");
    }
}
